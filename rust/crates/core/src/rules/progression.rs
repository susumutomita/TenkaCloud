//! Submission-only events reject configuration before the feature flag is read.
use crate::{
    bail,
    error::Result,
    model::{EventStatus, Problem, Runtime},
};

pub(crate) fn supports_gate(remove: bool, problems: &[Problem]) -> Result<()> {
    if !remove
        && problems
            .iter()
            .any(|p| p.runtime == Some(Runtime::Submission))
    {
        bail!(
            400,
            "Submission-only competitions do not support progression gates."
        );
    }
    Ok(())
}

pub(crate) fn edit_gate(
    enabled: bool,
    status: EventStatus,
    ctfd: bool,
    remove: bool,
) -> Result<()> {
    if !enabled {
        bail!(409, "feature_disabled" => "Progression gate is disabled.");
    }
    if status == EventStatus::Archived {
        bail!(409, "An archived event cannot be edited.");
    }
    if !remove && ctfd {
        bail!(
            409,
            "Configure prerequisites in CTFd for CTFd-scored events."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ctfd_only_allows_removal_and_archiving_closes_both() {
        assert!(edit_gate(true, EventStatus::Ready, true, false).is_err());
        assert_eq!(edit_gate(true, EventStatus::Ready, true, true), Ok(()));
        assert!(edit_gate(true, EventStatus::Archived, true, true).is_err());
    }
}
