//! Event decisions, in the order in which the organizer can observe them.
use crate::bail;
use crate::coordination::{assert_roster, coordinates};
use crate::error::Result;
use crate::model::{EventStatus, Problem};
use crate::ports::{MAX_EVENT_JOBS, MAX_JOBS};
use crate::schedule;
use std::collections::HashSet;

pub(crate) fn roster(problems: &[Problem], teams: usize) -> Result<()> {
    let battles = problems.iter().filter(|each| coordinates(each));
    if battles.count() > 1 {
        bail!(422, "Choose at most one coordination Battle per event.");
    }
    assert_roster(problems, teams)?;
    let distinct: HashSet<&String> = problems.iter().map(|each| &each.problem_id).collect();
    if distinct.len() != problems.len() {
        bail!(400, "Duplicate problem.");
    }
    Ok(())
}

pub(crate) fn capacity(demand: bool, entries: usize) -> Result<()> {
    let max_jobs = if demand { MAX_EVENT_JOBS } else { MAX_JOBS };
    if entries > max_jobs {
        if demand {
            bail!(
                422,
                "Choose at most {MAX_EVENT_JOBS} team/problem entries per event."
            );
        }
        bail!(
            422,
            "Local hosting supports at most 40 simultaneous team/problem environments."
        );
    }
    Ok(())
}

/// Local external events may adjust removal, but never schedule a deployment.
pub(crate) fn external_schedule<'a>(
    status: EventStatus,
    keys: impl Iterator<Item = &'a str> + Clone,
) -> Result<()> {
    if status == EventStatus::Ended && keys.clone().eq(["teardownAt"]) {
        return Ok(());
    }
    schedule_allowed(status, false, keys.filter(|key| *key != "teardownAt"))
}

pub(crate) fn cleanup_deadline(end: Option<i64>) -> Option<i64> {
    end.map(|at| at + 24 * 60 * 60 * 1000)
}

pub(crate) fn schedule_allowed<'a>(
    status: EventStatus,
    shared: bool,
    mut keys: impl Iterator<Item = &'a str> + Clone,
) -> Result<()> {
    const KEYS: [&str; 5] = [
        "startNow",
        "startsAt",
        "endsAt",
        "durationMinutes",
        "scoreboardFreezeMinutes",
    ];
    use EventStatus::{Deploying, Draft, Ended, Ready};

    let plannable = match status {
        Ready => true,
        Draft | Deploying => shared && !keys.clone().any(|key| key == "startNow"),
        Ended => shared && keys.clone().all(|key| schedule::KEYS.contains(&key)),
        _ => false,
    };
    if !plannable {
        bail!(409, "Deploy the event before scheduling it.");
    }
    let known = |key: &str| KEYS.contains(&key) || (shared && schedule::KEYS.contains(&key));
    if keys.any(|key| !known(key)) {
        bail!(
            422,
            "Automatic deploy/teardown schedules are not supported locally."
        );
    }
    Ok(())
}

/// Missing duration leaves the old end alone. An invalid duration is an error.
pub(crate) fn match_end(
    start_now: Option<bool>,
    has_start: bool,
    duration: Option<Option<i64>>,
    has_end: bool,
    now: i64,
) -> Result<Option<i64>> {
    let starts_now = match start_now {
        None => false,
        Some(true) => true,
        Some(false) => bail!(400, "startNow must be true."),
    };
    if starts_now && has_start {
        bail!(400, "Choose startNow or startsAt, not both.");
    }
    let Some(minutes) = duration else {
        return Ok(None);
    };
    let Some(minutes) = minutes.filter(|minutes| (5..=240).contains(minutes)) else {
        bail!(
            400,
            "The match length must be a whole number of minutes from 5 to 240."
        );
    };
    if !starts_now {
        bail!(400, "A match length can only be chosen when starting now.");
    }
    if has_end {
        bail!(400, "Choose a match length or an end time, not both.");
    }
    Ok(Some(now + minutes * 60_000))
}
pub(crate) fn freeze(
    starts: Option<i64>,
    ends: Option<i64>,
    minutes: Option<Option<i64>>,
) -> Result<Option<i64>> {
    if starts
        .zip(ends)
        .is_some_and(|(starts, ends)| ends <= starts)
    {
        bail!(400, "The end must be after the start.");
    }
    if let Some(minutes) = minutes {
        let minutes = minutes.filter(|minutes| (0..=180).contains(minutes));
        let Some(minutes) = minutes else {
            bail!(400, "Freeze minutes must be an integer from 0 to 180.");
        };
        return Ok(Some(minutes));
    }
    Ok(None)
}

pub(crate) fn ending(status: EventStatus) -> Result<bool> {
    if !matches!(status, EventStatus::Ready | EventStatus::Ended) {
        bail!(409, "Only a ready or ended event can end.");
    }
    Ok(status == EventStatus::Ready)
}

pub(crate) fn lock_changes(status: EventStatus, current: bool, locked: bool) -> Result<bool> {
    if !matches!(status, EventStatus::Ready | EventStatus::Ended) {
        bail!(409, "Event is not lockable.");
    }
    Ok(current != locked)
}

pub(crate) fn archivable(status: EventStatus) -> Result<()> {
    use EventStatus::{Draft, Ended, Teardown};
    if !matches!(status, Draft | Ended | Teardown) {
        bail!(409, "Event is not archivable.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hosting_capacity_includes_the_limit() {
        for (demand, limit) in [(false, 40), (true, 512)] {
            assert_eq!(capacity(demand, limit), Ok(()));
            assert!(capacity(demand, limit + 1).is_err());
        }
    }
    #[test]
    fn starting_now_uses_the_same_instant_for_both_ends() {
        assert_eq!(
            match_end(Some(true), false, Some(Some(10)), false, 123),
            Ok(Some(600123))
        );
        assert!(schedule_allowed(EventStatus::Draft, true, ["startNow"].into_iter()).is_err());
        assert_eq!(
            schedule_allowed(EventStatus::Draft, true, ["startsAt"].into_iter()),
            Ok(())
        );
    }
}
