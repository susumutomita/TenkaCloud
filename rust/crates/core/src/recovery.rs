//! The recovery judgement of an uptime Battle, reproducible from stored observations.

use serde_json::{Map, Value, json};

use crate::error::Result;
use crate::js::parse_date;
use crate::model::{HostedEvent, UptimeObservation};

/// A service that answers once is not a recovery; five minutes in a row is.
pub const RECOVERY_MINUTES: i64 = 5;
const MINUTE_MS: i64 = 60_000;

/// The whole minutes of play that are already over, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinishedMinutes {
    pub first: i64,
    pub last: i64,
}

pub fn finished_minutes(event: &HostedEvent, now: i64) -> Option<FinishedMinutes> {
    let starts = event.starts()?;
    // Observation stops at the end and while scoring is locked, so later minutes are not gaps.
    let locked = event
        .scoring_locked_at
        .as_deref()
        .filter(|_| event.scoring_locked)
        .and_then(parse_date);
    let until = now
        .min(event.ends().unwrap_or(now))
        .min(locked.unwrap_or(now));
    Some(FinishedMinutes {
        first: -(-starts).div_euclid(MINUTE_MS),
        last: until.div_euclid(MINUTE_MS) - 1,
    })
}

#[derive(Debug, Clone)]
pub struct Observation {
    pub minute: i64,
    pub checked_at: String,
    pub generation: String,
    pub services: Map<String, Value>,
    pub own_server: bool,
}

impl Observation {
    /// A service counts as answering only when both its registration and the server itself did.
    pub fn from_row(row: &UptimeObservation) -> Result<Self> {
        let endpoints: Map<String, Value> = serde_json::from_str(&row.endpoints_health)?;
        let server = |slot: &str| {
            row.host_hint_health
                .as_ref()
                .is_some_and(|hint| match slot {
                    "frontend" => hint.frontend,
                    "api" => hint.api,
                    _ => false,
                })
        };
        let services = endpoints
            .iter()
            .map(|(slot, health)| {
                let ok = health["ok"] == Value::Bool(true) && server(slot);
                (slot.clone(), Value::Bool(ok))
            })
            .collect();
        Ok(Self {
            minute: row.minute,
            checked_at: row.checked_at.clone(),
            generation: row.generation.clone(),
            services,
            own_server: row.own_server == Some(true),
        })
    }
    fn to_json(&self) -> Value {
        json!({
            "minute": self.minute,
            "checkedAt": self.checked_at,
            "generation": self.generation,
            "services": self.services,
            "ownServer": self.own_server,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Judgement {
    pub problem_id: String,
    pub verdict: &'static str,
    pub healthy_minutes: i64,
    pub minutes: FinishedMinutes,
    pub observations: Vec<Observation>,
}

impl Judgement {
    pub fn status(&self) -> Map<String, Value> {
        crate::object!({
            "problemId": self.problem_id,
            "verdict": self.verdict,
            "healthyMinutes": self.healthy_minutes,
            "requiredMinutes": RECOVERY_MINUTES,
        })
    }
    /// The status with its evidence. Judging the same minutes again gives the same verdict.
    pub fn evidence(&self) -> Map<String, Value> {
        let mut result = self.status();
        result.insert("firstMinute".into(), self.minutes.first.into());
        result.insert("lastMinute".into(), self.minutes.last.into());
        result.insert(
            "observations".into(),
            self.observations.iter().map(Observation::to_json).collect(),
        );
        result
    }
}

/// Walks back from the latest finished minute. Whatever stops the walk names the verdict, so a
/// missing minute, a full stop or one healthy minute can never read as a recovery.
pub fn judge(
    problem_id: &str,
    services: &[String],
    minutes: Option<FinishedMinutes>,
    observations: Vec<Observation>,
) -> Judgement {
    let minutes = minutes.unwrap_or(FinishedMinutes { first: 0, last: -1 });
    let result = |verdict, healthy_minutes, observations| Judgement {
        problem_id: problem_id.to_owned(),
        verdict,
        healthy_minutes,
        minutes,
        observations,
    };
    let in_play: Vec<Observation> = observations
        .into_iter()
        .filter(|entry| (minutes.first..=minutes.last).contains(&entry.minute))
        .collect();
    let foreign: Vec<Observation> = in_play
        .iter()
        .filter(|entry| !entry.own_server)
        .cloned()
        .collect();
    if !foreign.is_empty() {
        return result("violation", 0, foreign);
    }
    let mut used: Vec<Observation> = Vec::new();
    if services.is_empty() {
        return result("insufficient", 0, used);
    }
    for healthy in 0..RECOVERY_MINUTES {
        let minute = minutes.last - healthy;
        let Some(observed) = in_play.iter().rev().find(|entry| entry.minute == minute) else {
            return result("insufficient", healthy, used);
        };
        used.insert(0, observed.clone());
        if !services
            .iter()
            .all(|name| observed.services.get(name) == Some(&Value::Bool(true)))
        {
            return result(
                if healthy == 0 { "down" } else { "unstable" },
                healthy,
                used,
            );
        }
        if used
            .last()
            .is_some_and(|latest| latest.generation != observed.generation)
        {
            return result("unstable", healthy, used);
        }
    }
    result("recovered", RECOVERY_MINUTES, used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(minute: i64, ok: bool, own_server: bool) -> Observation {
        Observation {
            minute,
            checked_at: String::new(),
            generation: "g".into(),
            services: crate::object!({ "api": ok }),
            own_server,
        }
    }
    fn verdict(observations: Vec<Observation>) -> (&'static str, i64) {
        let minutes = Some(FinishedMinutes { first: 0, last: 9 });
        let judged = judge("battle", &["api".to_owned()], minutes, observations);
        (judged.verdict, judged.healthy_minutes)
    }

    #[test]
    fn only_five_observed_minutes_in_a_row_are_a_recovery() {
        let healthy = |range: std::ops::RangeInclusive<i64>| -> Vec<Observation> {
            range.map(|minute| observed(minute, true, true)).collect()
        };
        assert_eq!(verdict(healthy(5..=9)), ("recovered", 5));
        assert_eq!(verdict(healthy(7..=9)), ("insufficient", 3));
        assert_eq!(verdict(vec![observed(9, false, true)]), ("down", 0));
        let mut broken = healthy(8..=9);
        broken.push(observed(7, false, true));
        assert_eq!(verdict(broken), ("unstable", 2));
        let mut foreign = healthy(5..=9);
        foreign.push(observed(1, true, false));
        assert_eq!(verdict(foreign), ("violation", 0));
    }
}
