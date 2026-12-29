//! Whether a person can act on a team and send its one instruction.
use crate::{
    bail,
    error::Result,
    model::{DivisionActor, HostedEvent, TeamDivision, has_started, scoring_ended},
};

pub(crate) fn instructor(division: Option<TeamDivision>, actor: DivisionActor) -> Result<()> {
    if division != Some(TeamDivision::Ai) {
        bail!(404, "Only the AI division has an instruction.");
    }
    if actor != DivisionActor::Human {
        bail!(403, "division_forbidden" => "Only a person can send the instruction.");
    }
    Ok(())
}

pub(crate) fn spectator(read: bool, instructs: bool) -> Result<()> {
    if !read && !instructs {
        bail!(403, "division_read_only" => "In the AI division people only watch. Only the AI agent operates this team.");
    }
    Ok(())
}

pub(crate) fn before_start(event: &HostedEvent, now: i64) -> bool {
    !has_started(event, now) && !scoring_ended(event)
}
