//! Practice: whoever opens the page takes a seat of their own, in one reviewed Battle, alone and
//! for a limited time. There is no organizer, no invitation and no cloud, and nothing of it is
//! kept for long.

use serde::{Deserialize, Serialize};
use serde_json::{Map, json};

use crate::api::ApiResponse;
use crate::bail;
use crate::domain::HostingDomain;
use crate::error::Result;
use crate::js::{iso, parse_date};
use crate::model::{EventStatus, HostedEvent, JobStatus, object};
use crate::reconcile::Next;

/// The organization of a shared service that only holds practice. Nobody else can have its name.
pub const PRACTICE: &str = "practice";

/// The Battle that one player can play without an opponent.
pub const PRACTICE_BATTLE: &str = "crypto-battle";

/// The one request that needs no credential.
pub const TAKE_SEAT: (&str, &str) = ("POST", "/portal/practice");

/// How long a player can still read their result.
const RESULT_MS: i64 = 30 * 60_000;

const MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Practice {
    /// How many can play at the same time.
    pub seats: usize,
    /// How long each of them can.
    pub minutes: i64,
}

impl Practice {
    pub fn checked(self) -> Result<Self> {
        if !(1..=200).contains(&self.seats) {
            bail!(400, "Choose 1–200 seats for practice.");
        }
        // What the Battle itself accepts.
        if !(5..=240).contains(&self.minutes) {
            bail!(400, "Choose 5–240 minutes for practice.");
        }
        Ok(self)
    }
}

fn since(time: Option<&String>, now: i64) -> Option<i64> {
    time.and_then(|time| parse_date(time))
        .map(|time| now - time)
}

impl HostingDomain {
    /// A seat of one's own, and the key to it. It opens once its Battle is prepared.
    pub(crate) async fn take_seat(&self, practice: Practice) -> Result<ApiResponse> {
        let now = self.now();
        let events = self.store.events()?;
        let taken = events.iter().filter(|event| {
            matches!(event.status, EventStatus::Deploying | EventStatus::Ready)
                && event.ends().is_none_or(|ends| ends > now)
        });
        if taken.count() >= practice.seats {
            bail!(503, "practice_full" => "Every practice seat is taken. Try again in a few minutes.");
        }
        let seat = json!({
            "name": "Practice",
            "problems": [{ "problemId": PRACTICE_BATTLE }],
            "teams": [{ "internalSlug": "player" }],
        });
        let created = self.create_event(object(Some(&seat))?)?;
        let mut event = self
            .store
            .event(created["eventId"].as_str().unwrap_or_default())?;
        self.deploy_event(&mut event, &Map::new(), None).await?;
        let key = &created["teams"][0]["teamLoginKey"];
        let seat = json!({ "teamLoginKey": key, "minutes": practice.minutes });
        Ok(ApiResponse::new(201, seat))
    }

    /// Opens the seats that are ready, and clears away those whose time is over.
    pub(crate) fn keep_seats(&self, practice: Practice, next: &mut Next) -> Result<()> {
        for event in self.store.events()? {
            self.store
                .transaction(|| self.keep_seat(practice, event, next))?;
        }
        Ok(())
    }

    fn keep_seat(&self, practice: Practice, event: HostedEvent, next: &mut Next) -> Result<()> {
        let now = self.now();
        let mut event = self.current_event(&event.event_id)?;
        match event.status {
            EventStatus::Ready if event.starts_at.is_none() => {
                let ends = now + practice.minutes * MINUTE_MS;
                event.starts_at = Some(iso(now));
                event.ends_at = Some(iso(ends));
                next.at(ends);
                self.save_event(&mut event)
            }
            EventStatus::Ready | EventStatus::Ended => {
                let over = since(event.ends_at.as_ref(), now).unwrap_or(RESULT_MS);
                if over < RESULT_MS {
                    next.at(now + if over < 0 { -over } else { RESULT_MS - over });
                    return Ok(());
                }
                next.at(now);
                self.teardown_event(&mut event).map(drop)
            }
            EventStatus::Teardown => {
                let jobs = self.store.event_jobs(&event.event_id)?;
                if jobs.iter().all(|job| job.status == JobStatus::Deleted) {
                    self.matches.borrow_mut().remove(&event.event_id);
                    self.store.forget_event(&event.event_id)?;
                }
                Ok(())
            }
            // One that could not be prepared is no seat for anybody.
            EventStatus::Deploying => {
                let failed = |status| status == JobStatus::Failed;
                let jobs = self.store.event_jobs(&event.event_id)?;
                if jobs.iter().any(|job| failed(job.status)) {
                    next.at(now);
                    self.teardown_event(&mut event)?;
                }
                Ok(())
            }
            EventStatus::Draft | EventStatus::Archived => Ok(()),
        }
    }
}
