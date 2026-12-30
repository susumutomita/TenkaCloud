//! Choose a deployed Battle and retain recent runs when starting over.
use crate::{
    bail,
    coordination::battle,
    error::{Result, refuse_as},
    model::{Gate, HostedEvent, Job, JobStatus, Problem},
};
pub(crate) fn deployed<'a>(
    event: &'a HostedEvent,
    jobs: &[Job],
    problem_id: &str,
) -> Result<&'a Problem> {
    let deployed = jobs
        .iter()
        .any(|job| job.problem_id == problem_id && job.status == JobStatus::Complete);
    let problem = battle(event).filter(|each| deployed && each.problem_id == problem_id);
    let Some(problem) = problem else {
        return Err(refuse_as(404, "not_found", "not_found"));
    };
    Ok(problem)
}

pub(crate) fn history(current: &[String], run: &str, previous: &str) -> (Vec<String>, Vec<String>) {
    let mut runs = vec![run.to_owned(), previous.to_owned()];
    runs.extend(current.iter().skip(1).cloned());
    let retired = runs.split_off(runs.len().min(3));
    (runs, retired)
}

pub(crate) fn window(playing: Gate, moves: bool) -> Result<()> {
    if moves {
        // A move outside the scoring window is a 422, not the 409 of flag submission.
        let reason = match playing {
            Gate::Ok => None,
            Gate::Locked => Some("scoring_locked"),
            Gate::NotStarted { .. } | Gate::Ended { .. } => Some("event_ended"),
        };
        if let Some(reason) = reason {
            return Err(refuse_as(422, reason, reason));
        }
    } else if matches!(playing, Gate::NotStarted { .. }) {
        bail!(409, "The event has not started.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restarting_keeps_the_new_run_and_two_previous_runs() {
        let runs = ["c".into(), "b".into(), "a".into()];
        let (kept, retired) = history(&runs, "d", "c");
        assert_eq!(kept, ["d", "c", "b"]);
        assert_eq!(retired, ["a"]);
    }
}
