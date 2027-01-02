//! Checks around the asynchronous verifier. The caller reauthenticates before comparing.
use crate::{
    bail,
    error::Result,
    model::{HostedEvent, ScoreEvent, Team},
    score::projected_score,
};
pub(crate) fn local_score(event: &HostedEvent) -> Result<()> {
    if event.externally_scored() {
        bail!(409, "Submit answers and request hints in CTFd.");
    }
    Ok(())
}
pub(crate) fn unchanged(fresh: &Team, latest: &Team) -> Result<()> {
    if latest.snapshot != fresh.snapshot || latest.score_events != fresh.score_events {
        bail!(409, "scoring_state_changed" => "The score changed while this action was checked. Try again.");
    }
    Ok(())
}

pub(crate) fn scored(
    event: &HostedEvent,
    mut team: Team,
    events: Vec<ScoreEvent>,
    snapshot: Option<String>,
    completed: i64,
) -> Result<Team> {
    team.score.0 = projected_score(event, &events)?.total;
    team.snapshot = snapshot;
    team.completed_problems = completed;
    team.score_events = events;
    Ok(team)
}

pub(crate) fn external_score(event: &HostedEvent) -> Result<()> {
    if !event.externally_scored() {
        bail!(409, "External evaluation requires a CTFd-scored event.");
    }
    Ok(())
}

pub(crate) fn evaluation_job(
    jobs: Vec<crate::model::Job>,
    problem_id: &str,
) -> Result<crate::model::Job> {
    match jobs.into_iter().find(|job| job.problem_id == problem_id) {
        Some(job) if job.linkable() && job.kind()? == crate::model::DefinitionKind::Compose => {
            Ok(job)
        }
        _ => Err(crate::error::refuse(
            409,
            "This team has no running Docker environment for this problem.",
        )),
    }
}
