//! Events as the server describes them.

use std::collections::BTreeMap;
use tenkacloud_ui::changes::Change;
use tenkacloud_ui::parts::Tone;
use tenkacloud_ui::points::Points;

use serde::Deserialize;
use serde_json::Value;
use tenkacloud_core::js::{iso, parse_date};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Draft,
    Deploying,
    Ready,
    Ended,
    Teardown,
    Archived,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Draft => "DRAFT",
            Self::Deploying => "DEPLOYING",
            Self::Ready => "READY",
            Self::Ended => "ENDED",
            Self::Teardown => "TEARDOWN",
            Self::Archived => "ARCHIVED",
        }
    }

    /// The organizer ended it, whatever the clock says.
    pub fn is_over(self) -> bool {
        matches!(self, Self::Ended | Self::Teardown | Self::Archived)
    }
}

/// How far the removal of the environments has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Teardown {
    InProgress,
    Complete,
    Incomplete,
}

impl Teardown {
    pub fn name(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Complete => "complete",
            Self::Incomplete => "incomplete",
        }
    }
}

/// What an event is at a moment: one that is ready runs from its start to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Draft,
    Deploying,
    Ready,
    Running,
    Ended,
    Teardown,
    Archived,
}

impl Phase {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Ended | Self::Teardown | Self::Archived)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    Pending,
    InProgress,
    Complete,
    Failed,
    Deleting,
    Deleted,
    Stopped,
}

impl JobStatus {
    pub fn is_ready(self) -> bool {
        self == Self::Complete
    }

    pub fn failed(self) -> bool {
        self == Self::Failed
    }

    pub fn is_moving(self) -> bool {
        matches!(self, Self::Pending | Self::InProgress | Self::Deleting)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::InProgress => "IN_PROGRESS",
            Self::Complete => "COMPLETE",
            Self::Failed => "FAILED",
            Self::Deleting => "DELETING",
            Self::Deleted => "DELETED",
            Self::Stopped => "STOPPED",
        }
    }
}

/// The environment of one team for one problem.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub job_id: String,
    pub team_id: String,
    pub status: JobStatus,
    pub error: Option<String>,
    pub diagnostic: Option<Diagnostic>,
    /// `stop`, `restart` or `teardown`, while it is going on.
    pub operation: Option<String>,
    /// The step that is being carried out.
    pub progress: Option<String>,
    /// Not every environment can wait.
    #[serde(default = "yes")]
    pub stop_supported: bool,
    pub gateway_port: Option<u16>,
    /// Where AWS shows what it does for this environment.
    pub console: Option<String>,
    pub remaining_stack: Option<RemainingStack>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemainingStack {
    pub account_id: String,
    pub region: String,
    pub name: String,
    pub id: Option<String>,
    pub simulator: bool,
}

fn yes() -> bool {
    true
}

impl Job {
    /// The text for what it does now, or else for what it is.
    pub fn says(&self) -> String {
        match &self.operation {
            Some(operation) => format!("local_host.env_operation_{operation}"),
            None => format!("local_host.env_status_{}", self.status.name()),
        }
    }

    pub fn tone(&self) -> Tone {
        match self.status {
            _ if self.operation.is_some() => Tone::Info,
            JobStatus::Complete => Tone::Good,
            JobStatus::Failed => Tone::Bad,
            JobStatus::Stopped | JobStatus::Deleted => Tone::Quiet,
            _ => Tone::Info,
        }
    }

    pub fn is_moving(&self) -> bool {
        self.operation.is_some() || self.status.is_moving()
    }
}

/// Where the log of the server tells more about a failure.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub reference: String,
    pub operation: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub team_id: String,
    pub internal_slug: String,
    pub display_name: Option<String>,
    pub aws_account_id: Option<String>,
    pub team_login_key: Option<String>,
    pub agent_key: Option<String>,
    pub division: Option<String>,
    pub instruction_sent_at: Option<String>,
    #[serde(default)]
    pub recovery: Vec<Recovery>,
}

impl Team {
    pub fn name(&self) -> &str {
        let named = self.display_name.as_deref().filter(|name| !name.is_empty());
        named.unwrap_or(&self.internal_slug)
    }
}

/// Whether a team got its services back, as the server saw it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    pub problem_id: String,
    pub verdict: String,
    pub healthy_minutes: i64,
    pub required_minutes: i64,
    pub observations: Vec<Observation>,
}

/// What answered in one minute.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub checked_at: String,
    pub services: BTreeMap<String, bool>,
    pub own_server: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub problem_id: String,
    pub default_region: Option<String>,
    pub skill_catalog: Option<Value>,
}

/// Points that a team won or lost.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreEvent {
    pub job_id: String,
    pub problem_id: String,
    pub source: String,
    pub reason: Option<String>,
    pub assurance: Option<String>,
    pub edition: Option<String>,
    pub points: Points,
    pub result: String,
    pub occurred_at: String,
    /// The score after it.
    pub projected_total: Option<Points>,
}

impl From<&ScoreEvent> for Change {
    fn from(event: &ScoreEvent) -> Self {
        Self {
            problem_id: event.problem_id.clone(),
            source: event.source.clone(),
            reason: event.reason.clone(),
            points: event.points,
            occurred_at: event.occurred_at.clone(),
            projected_total: event.projected_total,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamScores {
    pub team_id: String,
    pub team_name: String,
    /// From the first to the last.
    pub events: Vec<ScoreEvent>,
    /// The total after everything, also what is too long ago to be listed.
    pub projected_total: Option<Points>,
    pub projected_by_problem: Option<BTreeMap<String, Points>>,
}

impl TeamScores {
    /// What the team is called, or else its identifier.
    pub fn name(&self) -> &str {
        Some(&*self.team_name)
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.team_id)
    }
}

/// People and agents compete apart from each other.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Divisions {
    pub agent_model: String,
    pub agent_budget: String,
}

/// A start that waits for every environment to be ready.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldStart {
    pub starts_at: String,
    pub ends_at: Option<String>,
}

/// What the clock should have done and could not.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleError {
    pub operation: String,
    pub since: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub event_id: String,
    pub name: String,
    pub status: Status,
    pub teardown_status: Option<Teardown>,
    pub team_count: usize,
    pub problem_count: usize,
    pub created_at: String,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub deploy_at: Option<String>,
    pub teardown_at: Option<String>,
    pub held_start: Option<HeldStart>,
    pub schedule_error: Option<ScheduleError>,
    pub time_zone: Option<String>,
    #[serde(default)]
    pub scoring_locked: bool,
    pub scoring_locked_at: Option<String>,
    pub scoring_authority: Option<String>,
    pub scoreboard_freeze_minutes: Option<i64>,
    pub divisions: Option<Divisions>,
    pub progression_gate: Option<Gate>,
    pub progression_gate_error: Option<String>,

    // Only an event that is asked for by itself has the rest.
    #[serde(default)]
    pub teams: Vec<Team>,
    #[serde(default)]
    pub problems: Vec<Target>,
    #[serde(default)]
    pub deployments_by_problem: BTreeMap<String, Vec<Job>>,
    pub score_events_by_team: Option<Vec<TeamScores>>,
}

/// Problems that stay closed until another one is solved.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gate {
    pub gate_problem_id: String,
    pub unlock_target_ids: Vec<String>,
    pub default_policy: String,
    pub completion_bonus: Option<i64>,
    #[serde(default)]
    pub team_overrides: BTreeMap<String, GateOverride>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateOverride {
    pub policy: Option<String>,
    pub completion_bonus: Option<i64>,
}

fn moment(text: Option<&String>) -> Option<i64> {
    parse_date(text?)
}

/// How many environments there are, and how they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub all: usize,
    pub ready: usize,
    pub failed: usize,
    pub moving: usize,
    pub stopped: usize,
}

impl Counts {
    pub fn of<'a>(jobs: impl Iterator<Item = &'a Job>) -> Self {
        jobs.fold(Self::default(), |counts, job| Self {
            all: counts.all + 1,
            ready: counts.ready + usize::from(job.status.is_ready()),
            failed: counts.failed + usize::from(job.status.failed()),
            moving: counts.moving + usize::from(job.status.is_moving()),
            stopped: counts.stopped + usize::from(job.status == JobStatus::Stopped),
        })
    }
}

impl Event {
    pub fn starts(&self) -> Option<i64> {
        moment(self.starts_at.as_ref())
    }

    pub fn ends(&self) -> Option<i64> {
        moment(self.ends_at.as_ref())
    }

    pub fn phase(&self, now: i64) -> Phase {
        match self.status {
            Status::Draft => Phase::Draft,
            Status::Deploying => Phase::Deploying,
            Status::Ended => Phase::Ended,
            Status::Teardown => Phase::Teardown,
            Status::Archived => Phase::Archived,
            Status::Ready if self.ends().is_some_and(|end| now >= end) => Phase::Ended,
            Status::Ready if self.starts().is_some_and(|start| now >= start) => Phase::Running,
            Status::Ready => Phase::Ready,
        }
    }

    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.deployments_by_problem.values().flatten()
    }

    pub fn jobs_of(&self, problem: &str) -> &[Job] {
        let jobs = self.deployments_by_problem.get(problem);
        jobs.map_or(&[], Vec::as_slice)
    }

    pub fn counts(&self) -> Counts {
        Counts::of(self.jobs())
    }

    /// When it would end if it started now: as reserved, or as long as a start that is held back
    /// would have lasted.
    pub fn reserved_end(&self, now: i64) -> Option<String> {
        let held = self.held_start.as_ref().filter(|_| self.ends_at.is_none());
        let Some(held) = held else {
            return self.ends_at.clone();
        };
        let length = moment(held.ends_at.as_ref())? - parse_date(&held.starts_at)?;
        Some(iso(now + length))
    }

    /// Something is being set up or removed.
    pub fn is_moving(&self) -> bool {
        self.teardown_status == Some(Teardown::InProgress)
            || self
                .jobs()
                .any(|job| job.operation.is_some() || job.status.is_moving())
    }

    /// The names of the teams that could not play yet.
    pub fn unready_teams(&self) -> Vec<&str> {
        let is_ready = |team: &&Team| {
            self.problems.iter().all(|problem| {
                self.jobs_of(&problem.problem_id).iter().any(|job| {
                    job.team_id == team.team_id
                        && job.status == JobStatus::Complete
                        && job.operation.is_none()
                })
            })
        };
        let unready = self.teams.iter().filter(|team| !is_ready(team));
        unready.map(Team::name).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::event;

    #[test]
    fn an_event_runs_between_its_start_and_its_end() {
        let at = |hour: u32| parse_date(&format!("2026-01-01T{hour:02}:00:00Z")).expect("a date");
        let ready = json!({ "startsAt": "2026-01-01T10:00:00Z", "endsAt": "2026-01-01T12:00:00Z" });
        let ready = event(ready);
        assert_eq!(ready.phase(at(9)), Phase::Ready);
        assert_eq!(ready.phase(at(10)), Phase::Running);
        assert_eq!(ready.phase(at(12)), Phase::Ended);
        // Without environments there is nothing to run.
        let draft = event(json!({ "status": "DRAFT", "startsAt": "2026-01-01T10:00:00Z" }));
        assert_eq!(draft.phase(at(11)), Phase::Draft);
        assert!(
            event(json!({ "status": "TEARDOWN" }))
                .phase(at(1))
                .is_over()
        );
        assert_eq!(event(json!({})).phase(at(1)), Phase::Ready);
    }

    #[test]
    fn a_held_start_keeps_the_length_of_the_event() {
        let now = parse_date("2026-01-02T00:00:00Z").expect("a date");
        let held = json!({ "startsAt": "2026-01-01T10:00:00Z", "endsAt": "2026-01-01T12:00:00Z" });
        let mut held = event(json!({ "heldStart": held }));
        let end = held.reserved_end(now);
        assert_eq!(end.as_deref(), Some("2026-01-02T02:00:00.000Z"));
        held.ends_at = Some("2026-01-03T00:00:00Z".into());
        assert_eq!(held.reserved_end(now), held.ends_at);
        assert_eq!(event(json!({})).reserved_end(now), None);
    }

    #[test]
    fn counts_environments() {
        let jobs = json!({ "deploymentsByProblem": { "p1": [
            { "jobId": "a", "teamId": "t1", "status": "COMPLETE" },
            { "jobId": "b", "teamId": "t2", "status": "FAILED" },
            { "jobId": "c", "teamId": "t2", "status": "IN_PROGRESS" },
            { "jobId": "d", "teamId": "t2", "status": "STOPPED" },
        ] } });
        let event = event(jobs);
        let counts = event.counts();
        assert_eq!(
            (counts.all, counts.ready, counts.failed, counts.moving),
            (4, 1, 1, 1)
        );
        assert!(event.is_moving());
        assert_eq!(event.unready_teams(), ["team-2"]);
    }

    #[test]
    fn a_team_is_ready_when_nothing_happens_to_it() {
        assert!(event(json!({})).unready_teams().is_empty());
        let restarting = json!({ "deploymentsByProblem": { "p1": [
            { "jobId": "a", "teamId": "t1", "status": "COMPLETE" },
            { "jobId": "b", "teamId": "t2", "status": "COMPLETE", "operation": "restart" },
        ] } });
        assert_eq!(event(restarting).unready_teams(), ["team-2"]);
    }
}
