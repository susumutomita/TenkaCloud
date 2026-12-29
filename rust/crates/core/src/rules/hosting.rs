//! Lifecycle checks run on either side of loading the jobs, in request order.
use crate::{
    bail,
    error::Result,
    model::{EventStatus, HostedEvent, JobStatus},
};

pub(crate) fn deploying(event: &HostedEvent) -> Result<bool> {
    // A torn-down event that never started (for example after a failed first deployment) can
    // be prepared again; an event that already ran is final and needs a new event instead.
    let torn_down = event.status == EventStatus::Teardown;
    let redeployable = torn_down && event.starts_at.is_none();
    if !matches!(event.status, EventStatus::Draft | EventStatus::Deploying) && !redeployable {
        if torn_down {
            bail!(
                409,
                "This event already ran and was torn down. Create a new event to host again."
            );
        }
        bail!(409, "This event has already been deployed.");
    }
    Ok(redeployable)
}

pub(crate) fn removing(status: EventStatus) -> Result<()> {
    if status == EventStatus::Archived {
        bail!(409, "An archived event has no environments to remove.");
    }
    Ok(())
}

pub(crate) fn retry_removal(status: EventStatus, empty: bool) -> Result<()> {
    // A torn-down event only accepts a retry while some cleanup is still owed.
    if status == EventStatus::Teardown && empty {
        bail!(
            409,
            "Every environment of this event has already been removed."
        );
    }
    Ok(())
}

pub(crate) fn seat(events: &[HostedEvent], seats: usize, now: i64) -> Result<()> {
    let taken = events.iter().filter(|event| {
        matches!(event.status, EventStatus::Deploying | EventStatus::Ready)
            && event.ends().is_none_or(|ends| ends > now)
    });
    if taken.count() >= seats {
        bail!(503, "practice_full" => "Every practice seat is taken. Try again in a few minutes.");
    }
    Ok(())
}

pub(crate) fn already_in_state(status: JobStatus, busy: bool, start: bool) -> Result<bool> {
    if busy {
        bail!(409, "container_busy" => "An environment operation is still in progress.");
    }
    if matches!(status, JobStatus::Deleted | JobStatus::Deleting) {
        bail!(
            409,
            "The organizer removed this environment. It cannot be reset from the portal."
        );
    }
    Ok(status
        == (if start {
            JobStatus::Complete
        } else {
            JobStatus::Stopped
        }))
}
