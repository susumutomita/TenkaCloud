//! Local launch and play permissions.

use crate::{bail, error::Result, model::EventStatus};

/// Only an archived local play record has fully yielded its place to the next challenge.
/// Ordinary events do not participate, irrespective of their name or team slug.
pub(crate) fn new_play(records: impl IntoIterator<Item = (bool, EventStatus)>) -> Result<()> {
    if records
        .into_iter()
        .any(|(marked, status)| marked && status != EventStatus::Archived)
    {
        bail!(409, "local_play_active" => "Finish the current challenge before starting another.");
    }
    Ok(())
}

/// The local Play timer can only be extended while the original challenge is running.
pub(crate) fn extended_end(status: EventStatus, end: Option<i64>, now: i64) -> Result<i64> {
    let Some(end) = end.filter(|end| status == EventStatus::Ready && *end > now) else {
        bail!(409, "Only a running challenge can be extended.");
    };
    end.checked_add(30 * 60_000)
        .ok_or_else(|| crate::error::refuse(422, "The new end is outside the supported time."))
}

/// A solved challenge ends early; a Battle always retains its chosen match length.
pub(crate) fn solved_play(complete: i64, count: usize, battle: bool) -> bool {
    !battle && count != 0 && complete >= count as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayPhase {
    Preparing,
    Playing,
    Solved,
    Cleaning,
    Ended,
    Failed,
    CleanupFailed,
    Interrupted,
}

/// Only values from the host's existing event, scoring and job records determine the view.
pub(crate) fn play_phase(
    status: EventStatus,
    started: bool,
    solved: bool,
    prepare_failed: bool,
    cleanup_failed: bool,
    interrupted: bool,
) -> PlayPhase {
    use EventStatus::*;
    match status {
        Archived if prepare_failed => PlayPhase::Failed,
        Archived if solved => PlayPhase::Solved,
        Archived => PlayPhase::Ended,
        Teardown if cleanup_failed => PlayPhase::CleanupFailed,
        Teardown | Ended => PlayPhase::Cleaning,
        Draft | Deploying => PlayPhase::Preparing,
        Ready if !started => PlayPhase::Preparing,
        Ready if solved => PlayPhase::Cleaning,
        Ready if interrupted => PlayPhase::Interrupted,
        Ready => PlayPhase::Playing,
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Opening {
    pub digest: String,
    pub until: i64,
    pub version: i64,
}

impl Opening {
    pub fn redeem(&self, digest: &str, now: i64) -> Option<i64> {
        (now < self.until && crate::js::same_digest(digest, &self.digest)).then_some(self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unarchived_local_play_records_hold_the_place() {
        use EventStatus::*;
        for status in [Draft, Deploying, Ready, Ended, Teardown, Archived] {
            assert!(new_play([(false, status)]).is_ok());
            assert_eq!(new_play([(true, status)]).is_ok(), status == Archived);
        }
        assert!(new_play([(false, Ready), (true, Archived)]).is_ok());
        assert!(new_play([(true, Teardown), (false, Ready)]).is_err());
    }

    #[test]
    fn a_code_expires_on_the_tenth_minute() {
        let digest = crate::js::sha256_hex("test");
        let opening = Opening {
            digest: digest.clone(),
            until: 600_000,
            version: 5,
        };
        assert_eq!(opening.redeem(&digest, 599_999), Some(5));
        assert_eq!(opening.redeem(&digest, 600_000), None);
        assert_eq!(opening.redeem(&crate::js::sha256_hex("wrong"), 0), None);
    }
}
