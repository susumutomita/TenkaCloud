//! What happens to an event of a shared service at the times its organizers chose: its
//! environments are deployed and removed, and it starts, if every team can.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::domain::HostingDomain;
use crate::error::Result;
use crate::js::iso;
use crate::model::{EventStatus, HostedEvent, JobStatus};
use crate::reconcile::Next;
use crate::{bail, js};

/// What a chosen time may lie in the past, because clocks differ.
const SLACK_MS: i64 = 60_000;
/// How long until an operation that was refused is tried again.
const RETRY_MS: i64 = 60_000;
pub(crate) const KEYS: [&str; 3] = ["deployAt", "teardownAt", "timeZone"];

/// The start and the end of a match in which not every team could have played.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldStart {
    pub starts_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
}

impl HeldStart {
    /// The end of the same match if it begins at `start`.
    pub(crate) fn end_from(&self, start: Option<i64>) -> Option<String> {
        let end = js::parse_date(self.ends_at.as_deref()?)?;
        Some(iso(start? + end - js::parse_date(&self.starts_at)?))
    }
}

/// Why something did not happen at its time. It is tried again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleError {
    pub operation: String,
    pub since: String,
    pub message: String,
    /// When it was last tried, if that was accepted and failed later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at: Option<String>,
}

fn due(time: Option<&String>, now: i64) -> Option<bool> {
    let time = time.and_then(|time| js::parse_date(time))?;
    Some(time <= now)
}

/// The name of a time zone in the IANA database, by its shape. Only people read it.
pub(crate) fn time_zone(value: &Value) -> Result<String> {
    let named = |name: &&str| {
        (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"/_+-".contains(&byte))
    };
    match value.as_str().filter(named) {
        Some(name) => Ok(name.to_owned()),
        None => bail!(400, "timeZone must be the name of an IANA time zone."),
    }
}

/// Refuses times that are over, and an order in which nobody could play.
pub(crate) fn assert_order(event: &HostedEvent, body: &Map<String, Value>, now: i64) -> Result<()> {
    let time = |value: &Option<String>| value.as_deref().and_then(js::parse_date);
    let over = |key: &str, value: &Option<String>| {
        body.contains_key(key) && time(value).is_some_and(|time| time < now - SLACK_MS)
    };
    if over("startsAt", &event.starts_at) {
        bail!(400, "past_starts_at" => "The start is in the past. Start the event now, or choose a later time.");
    }
    if over("endsAt", &event.ends_at) {
        bail!(400, "past_ends_at" => "The end is in the past. End the event now, or choose a later time.");
    }
    if over("teardownAt", &event.teardown_at) {
        bail!(400, "past_teardown_at" => "The removal is in the past. Remove the environments now, or choose a later time.");
    }
    if over("deployAt", &event.deploy_at) {
        bail!(400, "past_deploy_at" => "The deployment is in the past. Deploy now, or choose a later time.");
    }
    let ends = time(&event.ends_at);
    let before = |first: Option<i64>, second: Option<i64>| {
        first
            .zip(second)
            .is_some_and(|(first, second)| first < second)
    };
    if before(time(&event.teardown_at), ends) {
        bail!(400, "teardown_before_ends" => "The environments cannot be removed before the event ends.");
    }
    if before(ends, time(&event.deploy_at)) {
        bail!(400, "deploy_after_ends" => "The environments cannot be deployed after the event ends.");
    }
    let deployed = event.status != EventStatus::Draft;
    if deployed && body.get("deployAt").is_some_and(|time| !time.is_null()) {
        bail!(409, "already_deployed" => "This event has already been deployed.");
    }
    if !deployed && before(time(&event.starts_at), time(&event.deploy_at)) {
        bail!(400, "deploy_after_starts" => "The environments cannot be deployed after the event starts.");
    }
    Ok(())
}

impl HostingDomain {
    /// Decides, once its time has come, whether an event starts for everybody or for nobody.
    pub(crate) fn decide_start(&self, event: &mut HostedEvent) -> Result<()> {
        let now = self.now();
        if !event.awaits_teams || due(event.starts_at.as_ref(), now) != Some(true) {
            return Ok(());
        }
        event.awaits_teams = false;
        let waits = matches!(
            event.status,
            EventStatus::Draft | EventStatus::Deploying | EventStatus::Ready
        );
        if waits {
            let jobs = self.store.event_jobs(&event.event_id)?;
            let ready = event.status == EventStatus::Ready && jobs.iter().all(|job| job.linkable());
            if !ready && let Some(starts_at) = event.starts_at.take() {
                let ends_at = event.ends_at.take();
                event.held_start = Some(HeldStart { starts_at, ends_at });
                self.audit("schedule", "event.start_held", &event.event_id, None)?;
            }
        }
        self.save_event(event)
    }

    /// Begins what is due for this event. Says when to look again, if something still is to come.
    pub(crate) fn keep_schedule(&self, event: &mut HostedEvent, next: &mut Next) -> Result<()> {
        use EventStatus::{Deploying, Draft, Ended, Ready, Teardown};
        let now = self.now();
        self.store.transaction(|| self.decide_start(event))?;
        let mut later = |time: &Option<String>| {
            if let Some(time) = time.as_deref().and_then(js::parse_date) {
                next.at(if time > now { time } else { now + RETRY_MS });
            }
        };
        if event.awaits_teams {
            later(&event.starts_at);
        }
        if event.status == Draft && event.held_start.is_none() && event.deploy_at.is_some() {
            later(&event.deploy_at);
            if due(event.deploy_at.as_ref(), now) == Some(true) {
                let id = event.event_id.clone();
                let key = format!("the scheduled deployment of event {id}");
                self.attend(key, move |host| async move {
                    let mut event = host.store.event(&id)?;
                    // An organizer may have decided otherwise since.
                    if event.status != Draft || due(event.deploy_at.as_ref(), now) != Some(true) {
                        return Ok(());
                    }
                    let deployed = host.deploy_event(&mut event, &Map::new(), None).await;
                    host.scheduled(&id, "deploy", deployed.map(drop))
                });
            }
        }
        if matches!(event.status, Deploying | Ready | Ended) && event.teardown_at.is_some() {
            later(&event.teardown_at);
            if due(event.teardown_at.as_ref(), now) == Some(true) {
                let removed = self.store.transaction(|| {
                    self.assert_idle(&event.event_id)?;
                    let mut event = self.current_event(&event.event_id)?;
                    if event.status == Ready {
                        self.end_event(&mut event)?;
                    }
                    self.teardown_event(&mut event)
                });
                self.scheduled(&event.event_id, "teardown", removed.map(drop))?;
                *event = self.store.event(&event.event_id)?;
            }
        }
        if event.status == Teardown && event.teardown_at.is_some() {
            later(&event.teardown_at);
            if due(event.teardown_at.as_ref(), now) == Some(true) {
                self.store.transaction(|| self.finish_removal(event))?;
            }
        }
        Ok(())
    }

    /// Nobody watches a removal that was left to the service. What could not be removed is told,
    /// and tried again until it is gone.
    fn finish_removal(&self, event: &mut HostedEvent) -> Result<()> {
        let jobs = self.store.event_jobs(&event.event_id)?;
        if jobs.iter().any(|job| self.changing(job)) {
            return Ok(());
        }
        let left = jobs.iter().filter(|job| job.status != JobStatus::Deleted);
        let left = left.count();
        if left == 0 {
            event.schedule_error = None;
            return self.save_event(event);
        }
        let now = self.now();
        let known = event.schedule_error.take();
        let known = known.filter(|known| known.tried_at.is_some());
        let tried = known.as_ref().and_then(|known| known.tried_at.as_deref());
        let tried = tried.and_then(js::parse_date);
        let again = tried.is_some_and(|tried| tried + RETRY_MS <= now);
        event.schedule_error = Some(ScheduleError {
            operation: "teardown".to_owned(),
            since: known.map_or_else(|| iso(now), |known| known.since),
            message: format!(
                "{left} of {} environments could not be removed. Their deployments say why.",
                jobs.len()
            ),
            tried_at: Some(iso(tried.filter(|_| !again).unwrap_or(now))),
        });
        if again {
            self.teardown_event(event)?;
        }
        self.save_event(event)
    }

    /// Writes down how an operation went that no request waits for.
    fn scheduled(&self, event_id: &str, operation: &str, done: Result<()>) -> Result<()> {
        self.store.transaction(|| {
            let mut event = self.store.event(event_id)?;
            let known = event.schedule_error.as_ref();
            match done {
                Ok(()) => {
                    event.schedule_error = None;
                    let action = format!("event.{operation}");
                    self.audit("schedule", &action, event_id, None)?;
                }
                Err(error) => {
                    // Anything but a refusal is a failure of the host, whose log says more.
                    let Some(refusal) = error.host_error() else {
                        return Err(error);
                    };
                    let message = refusal.message.clone();
                    if known.is_some_and(|it| it.operation == operation && it.message == message) {
                        return Ok(());
                    }
                    event.schedule_error = Some(ScheduleError {
                        operation: operation.to_owned(),
                        since: iso(self.now()),
                        message,
                        tried_at: None,
                    });
                }
            }
            self.save_event(&mut event)
        })
    }
}

/// What an organizer's schedule request answers beyond the start and the end.
pub(crate) fn answered(
    event: &HostedEvent,
    body: &Map<String, Value>,
    view: &mut Map<String, Value>,
) {
    for (key, value) in [
        ("teardownAt", &event.teardown_at),
        ("deployAt", &event.deploy_at),
        ("timeZone", &event.time_zone),
    ] {
        if body.contains_key(key) {
            view.insert(key.into(), json!(value));
        }
    }
}
