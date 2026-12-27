//! Hosting by several processes. Accepted work belongs to nobody: the stored rows say what is
//! unfinished, one process at a time looks at them again and again, and whatever an earlier
//! process left behind goes on from there.

use std::rc::Rc;

use crate::disruption_catalog::declared_disruptions;
use crate::domain::HostingDomain;
use crate::error::Result;
use crate::model::{EventStatus, HostedEvent, Problem};
use crate::scoring::uptime_definition;

/// How often running work is looked after, and a competition that something happens in by itself.
const WORK_MS: i64 = 5_000;
const PLAY_MS: i64 = 10_000;

/// Ends when the work it was made for ends, in whichever way.
struct Attended {
    host: Rc<HostingDomain>,
    key: String,
}

impl Drop for Attended {
    fn drop(&mut self) {
        self.host.attended.borrow_mut().remove(&self.key);
        self.host.idle.notify_waiters();
    }
}

/// The earliest of the times at which something has to be looked at.
#[derive(Default)]
pub(crate) struct Next(Option<i64>);

impl Next {
    pub(crate) fn at(&mut self, time: i64) {
        self.0 = Some(self.0.map_or(time, |next| next.min(time)));
    }
}

impl HostingDomain {
    /// Starts `work` beyond this call, unless what began under the same `key` still runs.
    pub(crate) fn attend<F: Future<Output = Result<()>> + 'static>(
        &self,
        key: String,
        work: impl FnOnce(Rc<Self>) -> F,
    ) {
        let Some(host) = self.weak().upgrade() else {
            return;
        };
        if !self.attended.borrow_mut().insert(key.clone()) {
            return;
        }
        let work = work(Rc::clone(&host));
        let attended = Attended { host, key };
        self.platform.spawn(Box::pin(async move {
            if let Err(error) = work.await {
                let Attended { host, key } = &attended;
                host.platform.log(&format!("Work on {key} failed: {error}"));
            }
        }));
    }

    /// Whether anything that an earlier look began still runs in this process.
    pub fn attending(&self) -> bool {
        !self.attended.borrow().is_empty()
    }

    /// Whether something accepted is still to be done now.
    pub fn waiting(&self) -> Result<bool> {
        let due = self.disruptions_due(&mut Next::default())?;
        Ok(due || !self.store.unfinished_jobs()?.is_empty())
    }

    /// One look at everything unfinished, by the one process that may do it now. Returns when the
    /// next look is worthwhile, or nothing while only a request can cause more work.
    pub fn reconcile(&self) -> Result<Option<i64>> {
        let now = self.now();
        let mut next = Next::default();
        for id in self.store.unfinished_jobs()? {
            next.at(now + WORK_MS);
            self.attend(format!("environment {id}"), move |host| async move {
                host.continue_job(&id).await
            });
        }
        let mut triggers = false;
        for mut event in self.store.open_events()? {
            self.keep_schedule(&mut event, &mut next)?;
            if !matches!(event.status, EventStatus::Deploying | EventStatus::Ready) {
                continue;
            }
            if event.status == EventStatus::Deploying {
                self.promote_if_deployed(&event.event_id)?;
                continue;
            }
            let (scored, triggered) = self.plays_by_itself(&event)?;
            let over = event.ends().is_some_and(|ends| ends <= now);
            let Some(starts) = event.starts().filter(|_| !over && (scored || triggered)) else {
                continue;
            };
            if starts > now {
                next.at(starts);
                continue;
            }
            next.at(now + PLAY_MS);
            triggers |= triggered;
            if scored {
                self.score_event(&event)?;
            }
        }
        if let Some(practice) = &self.settings.practice {
            self.keep_seats(practice, &mut next)?;
        }
        let served = if triggers {
            self.disruption_tick()
        } else {
            self.serve_disruptions()
        };
        if let Err(error) = served {
            self.platform
                .log(&format!("Work on disruptions failed: {error}"));
        }
        self.disruptions_due(&mut next)?;
        Ok(next.0)
    }

    /// Whether an event scores its running environments, and whether it disrupts them.
    fn plays_by_itself(&self, event: &HostedEvent) -> Result<(bool, bool)> {
        let disrupts = self.engine.disruption_adapter().is_some();
        let triggered = |problem: &Problem| -> Result<bool> {
            let declared = declared_disruptions(problem)?.0;
            Ok(declared
                .iter()
                .any(|entry| entry.triggers.as_ref().is_some_and(|each| !each.is_empty())))
        };
        let (mut scored, mut disrupted) = (false, false);
        for problem in &event.problems {
            scored |= uptime_definition(&problem.definition)?.is_some();
            disrupted |= disrupts && triggered(problem)?;
        }
        Ok((scored, disrupted))
    }

    /// Scores the current minute of each environment that has not been scored yet.
    fn score_event(&self, event: &HostedEvent) -> Result<()> {
        for job in self.store.event_jobs(&event.event_id)? {
            let key = format!("the score of environment {}", job.job_id);
            self.attend(key, move |host| async move {
                host.score_minute(job, host.current_minute()).await
            });
        }
        Ok(())
    }
}
