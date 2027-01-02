//! Local hosting's durable records. Private runtime descriptors never enter browser responses.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bail;
use crate::error::{Fault, Result, refuse};
use crate::js::{self, Num};
use crate::pinned::Definition;
use crate::schedule::{HeldStart, ScheduleError};

type Extra = Map<String, Value>;

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    #[default]
    Docker,
    Coordination,
    Cloudformation,
    Submission,
    Application,
    /// Clouds other than AWS, or several clouds at once.
    Cloud,
}

impl Runtime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Coordination => "coordination",
            Self::Cloudformation => "cloudformation",
            Self::Submission => "submission",
            Self::Application => "application",
            Self::Cloud => "cloud",
        }
    }
    /// What the portal names as this runtime's provider.
    pub fn provider(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Coordination | Self::Application => "local",
            Self::Cloudformation => "aws",
            Self::Submission => "native",
            Self::Cloud => "composite",
        }
    }
}

/// A problem of the catalog that cannot be chosen here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    pub problem_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub english_name: Option<String>,
    /// What is missing here: `amazon`, `clouds`, `docker` or `machine`, or the operator's `account`
    /// of a shared service that could run it. For anything else, only the reason tells.
    pub lacks: String,
    pub reason: String,
}

impl LeftOut {
    pub fn new(problem_id: &str, reason: &Fault) -> Self {
        Self {
            problem_id: problem_id.into(),
            name: None,
            english_name: None,
            lacks: reason.kind().into(),
            reason: reason.to_string(),
        }
    }
}

impl fmt::Display for LeftOut {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            problem_id, reason, ..
        } = self;
        write!(to, "Not offered: {problem_id}, because {reason}.")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub problem_id: String,
    pub name: String,
    pub definition: Definition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Runtime>,
    /// Organizer-only catalog text; never copied into a participant response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organizer_content: Option<Value>,
    /// What the organizer's list of problems shows, likewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organizer_metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_catalog: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_catalog: Option<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Problem {
    pub fn runtime(&self) -> Runtime {
        self.runtime.unwrap_or_default()
    }
}

/// Which runtime owns a pinned problem definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinitionKind {
    Compose,
    Coordination,
    Cloudformation,
    Submission,
    Application,
    Cloud,
}

impl DefinitionKind {
    /// Whether a stopped environment keeps its state; without that it can only be removed.
    pub fn pausable(self) -> bool {
        !matches!(self, Self::Cloudformation | Self::Application | Self::Cloud)
    }
}

pub fn definition_kind(definition: &Definition) -> Result<DefinitionKind> {
    match definition.member("kind")? {
        Value::Null => Ok(DefinitionKind::Compose),
        Value::String(kind) if kind == "coordination" => Ok(DefinitionKind::Coordination),
        Value::String(kind) if kind == "cloudformation" => Ok(DefinitionKind::Cloudformation),
        Value::String(kind) if kind == "submission" => Ok(DefinitionKind::Submission),
        Value::String(kind) if kind == "application" => Ok(DefinitionKind::Application),
        Value::String(kind) if kind == "cloud" => Ok(DefinitionKind::Cloud),
        kind => Err(Fault::internal(format!(
            "Unknown problem definition kind: {kind}"
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum EventStatus {
    Draft,
    Deploying,
    Ready,
    Ended,
    Teardown,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDivisions {
    pub agent_model: String,
    pub agent_budget: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedEvent {
    pub event_id: String,
    pub name: String,
    pub status: EventStatus,
    /// Set by the server only for an exercise started through the local Play operation.
    /// Omission keeps older records and explicitly created tournaments ordinary events.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_play: bool,
    /// Teardown shortens ends_at even on a voluntary exit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ended_by_player: bool,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
    /// When the environments of an event of a shared service are deployed and removed by
    /// themselves, and why that did not happen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deploy_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teardown_at: Option<String>,
    /// Only newly created externally scored events opt into this relative deadline.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cleanup_follows_end: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_error: Option<ScheduleError>,
    /// The start is still to be decided, once its time has come: only if every team can play.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaits_teams: bool,
    /// The start that did not happen. Only an organizer can choose another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_start: Option<HeldStart>,
    /// In which its organizers chose the times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    /// Unix seconds.
    pub expires_at: i64,
    pub scoring_locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_locked_at: Option<String>,
    /// Elapsed lock time excluded from the shared Battle clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordination_paused_ms: Option<i64>,
    /// The kept matches of its Battle since it was first started over, the current one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coordination_runs: Vec<String>,
    pub scoreboard_freeze_minutes: i64,
    pub problems: Vec<Problem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progression_gate: Option<Value>,
    /// `on-demand`: participants start their own bounded Docker environments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_isolation_version: Option<i64>,
    /// `external` (formerly `ctfd`); omission preserves native host scoring. Fixed at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_authority: Option<String>,
    /// Issue #3591: every team of this event belongs to a division. Fixed at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divisions: Option<EventDivisions>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl HostedEvent {
    pub fn starts(&self) -> Option<i64> {
        self.starts_at.as_deref().and_then(js::parse_date)
    }
    pub fn ends(&self) -> Option<i64> {
        self.ends_at.as_deref().and_then(js::parse_date)
    }
    pub fn on_demand(&self) -> bool {
        self.container_mode.as_deref() == Some("on-demand")
    }
    pub fn externally_scored(&self) -> bool {
        matches!(self.scoring_authority.as_deref(), Some("external" | "ctfd"))
    }
    pub fn problem(&self, problem_id: &str) -> Option<&Problem> {
        self.problems
            .iter()
            .find(|problem| problem.problem_id == problem_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Ok,
    Wrong,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreEvent {
    pub job_id: String,
    pub problem_id: String,
    pub source: String,
    pub points: Num,
    pub result: Verdict,
    pub occurred_at: String,
    /// The revealed hint of a `hint` event whose runtime keeps no other record of reveals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_id: Option<String>,
    /// Which answer of a problem that asks for several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag_id: Option<String>,
    /// An accepted answer that leaves others of the same problem to be found.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assurance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ScoreEvent {
    pub fn new(job_id: &str, problem_id: &str, source: &str, points: f64, at: String) -> Self {
        Self {
            job_id: job_id.to_owned(),
            problem_id: problem_id.to_owned(),
            source: source.to_owned(),
            points: Num(points),
            result: Verdict::Ok,
            occurred_at: at,
            hint_id: None,
            flag_id: None,
            partial: false,
            assurance: None,
            edition: None,
            extra: Extra::new(),
        }
    }
    #[must_use]
    pub fn with_result(mut self, result: Verdict) -> Self {
        self.result = result;
        self
    }
    /// An accepted answer. A problem counts as completed once it has one.
    pub fn is_solve(&self) -> bool {
        (self.source == "flag" || self.source == "self-report")
            && self.result == Verdict::Ok
            && !self.partial
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamDivision {
    Human,
    Pair,
    Ai,
}

pub const TEAM_DIVISIONS: [TeamDivision; 3] =
    [TeamDivision::Human, TeamDivision::Pair, TeamDivision::Ai];

/// Which of a team's two credentials signed in. The host decides it, never the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DivisionActor {
    Human,
    Agent,
}

/// Organizer-supplied binding, independent of endpoints, AWS IDs and secret values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SimulatorAuthority {
    pub authority_id: String,
    pub generation: i64,
}

impl SimulatorAuthority {
    fn valid(&self) -> bool {
        (1..=128).contains(&self.authority_id.len())
            && self
                .authority_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            && (1..=js::MAX_SAFE_INTEGER).contains(&self.generation)
    }
}

pub fn authority_unavailable() -> Fault {
    crate::error::refuse_as(
        409,
        "The retained Simulator authority is unavailable or does not match its binding. No fallback is permitted.",
        "simulator_authority_unavailable",
    )
}

pub fn authority_binding(value: Option<&Value>) -> Result<Option<SimulatorAuthority>> {
    let Some(value) = value else { return Ok(None) };
    let binding = serde_json::from_value::<SimulatorAuthority>(value.clone())
        .map_err(|_| authority_unavailable())?;
    checked_authority(Some(&binding))
}

pub fn checked_authority(
    binding: Option<&SimulatorAuthority>,
) -> Result<Option<SimulatorAuthority>> {
    match binding {
        Some(binding) if !binding.valid() => Err(authority_unavailable()),
        binding => Ok(binding.cloned()),
    }
}

/// A competitor account prepared with `competitor-bootstrap.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsTarget {
    /// Explicit internal binding; participant requests cannot choose a transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulator_authority: Option<SimulatorAuthority>,
    pub account_id: String,
    pub role_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub team_id: String,
    pub event_id: String,
    pub internal_slug: String,
    pub display_name: String,
    pub login_key: String,
    pub snapshot: Option<String>,
    pub score: Num,
    pub completed_problems: i64,
    pub score_events: Vec<ScoreEvent>,
    /// Where this team's cloud problems are deployed; required when the event has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws: Option<AwsTarget>,
    /// Which registered connections to other clouds this team's problems use, by their name.
    #[serde(
        default,
        rename = "nonAwsCredentialTeamSlug",
        skip_serializing_if = "Option::is_none"
    )]
    pub cloud_connection: Option<String>,
    /// Set for every team of an event with divisions, and for no other team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub division: Option<TeamDivision>,
    /// The AI agent's own credential in the `pair` and `ai` divisions; stored like `login_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Registration is host-local; the shared ExternalId stays in its private key file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitorAccount {
    /// Distinguishes delete/re-register while verification is awaiting transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulator_authority: Option<SimulatorAuthority>,
    pub aws_account_id: String,
    pub region: String,
    pub competitor_role_name: String,
    /// TenkaCloud itself runs in this account too, and the organizer accepted what that means.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hosting_account: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    Pending,
    InProgress,
    Complete,
    Failed,
    /// The organizer halted this one environment; containers and data are kept.
    Stopped,
    Deleting,
    Deleted,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::InProgress => "IN_PROGRESS",
            Self::Complete => "COMPLETE",
            Self::Failed => "FAILED",
            Self::Stopped => "STOPPED",
            Self::Deleting => "DELETING",
            Self::Deleted => "DELETED",
        }
    }
}

/// Organizer operations on one team/problem environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobOperation {
    Stop,
    Restart,
    Teardown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FailedOperation {
    Start,
    Stop,
    Restart,
    Teardown,
    Recover,
}

impl From<JobOperation> for FailedOperation {
    fn from(operation: JobOperation) -> Self {
        match operation {
            JobOperation::Stop => Self::Stop,
            JobOperation::Restart => Self::Restart,
            JobOperation::Teardown => Self::Teardown,
        }
    }
}

/// Correlates an on-demand failure with organizer deployment details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub reference: String,
    pub operation: FailedOperation,
    pub problem_id: String,
}

/// Durable declared Compose host port → assigned host port, stored with its owning job.
pub type RuntimePorts = std::collections::BTreeMap<String, u16>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// Required before first creation, including deferred jobs after controller restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_isolation_version: Option<i64>,
    pub job_id: String,
    pub event_id: String,
    pub team_id: String,
    pub problem_id: String,
    pub definition: Definition,
    pub offset: i64,
    /// Exact Compose port ownership, retained while stopped. Missing means a legacy offset plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_ports: Option<RuntimePorts>,
    /// Active-only gateway slot; releasing it never changes the runtime port map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_slot: Option<i64>,
    pub status: JobStatus,
    /// Committed before a runtime can be created; retained until physical cleanup succeeds.
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<Diagnostic>,
    /// Successful creation time for this deployment generation; resuming preserves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed_at: Option<i64>,
    /// An organizer operation on this single environment that has not finished yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<JobOperation>,
    /// When the removal that is under way began, for every process that waits for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removing_since: Option<i64>,
    /// A managed local shutdown stopped this runtime; resume in place without recreating it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resume_after_local_down: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Job {
    pub fn kind(&self) -> Result<DefinitionKind> {
        definition_kind(&self.definition)
    }
    /// Whether its unit only names stored state of a Battle, and nothing outside the database.
    pub fn is_native(&self) -> Result<bool> {
        let kind = self.kind()?;
        Ok(matches!(
            kind,
            DefinitionKind::Coordination | DefinitionKind::Submission
        ))
    }
    /// An accepted change of this environment has not ended.
    pub fn unfinished(&self) -> bool {
        use JobStatus::{Deleting, InProgress, Pending};
        self.operation.is_some() || matches!(self.status, Pending | InProgress | Deleting)
    }
    /// Only a running environment that no organizer operation is changing is handed out.
    pub fn linkable(&self) -> bool {
        self.status == JobStatus::Complete && self.operation.is_none()
    }
    /// When this team could begin to play: with the event, or with an environment that came later.
    pub fn playable_since(&self, event: &HostedEvent) -> Option<i64> {
        let deployed_at = self.deployed_at.filter(|at| *at != 0)?;
        Some(
            event
                .starts()
                .map_or(deployed_at, |starts| starts.max(deployed_at)),
        )
    }
    /// The same deployment generation: unit, definition and creation time.
    pub fn same_generation(&self, other: &Self) -> bool {
        self.unit == other.unit
            && self.definition == other.definition
            && self.deployed_at == other.deployed_at
    }
}

/// One team's uptime scorer state. The generation changes when its stack is redeployed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UptimeState {
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoints_health: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_hint_health: Option<HostHintHealth>,
    /// How the last minute's attacks ended: `{ checkedAt, probes }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_probes: Option<Value>,
    /// Where the counter of blocked attacks stood.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Kinds of the bonuses that are paid once. A new deployment does not earn them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bonus_awarded: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHintHealth {
    pub frontend: bool,
    pub api: bool,
    pub checked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UptimeOverride {
    pub slot: String,
    pub override_url: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UptimeObservation {
    pub event_id: String,
    pub team_id: String,
    pub problem_id: String,
    pub minute: i64,
    pub generation: String,
    pub checked_at: String,
    pub score_delta: Num,
    pub endpoints_health: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_hint_health: Option<HostHintHealth>,
    /// Whether both registrations named this team's own server. Absent on older rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_server: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Context {
    pub event: HostedEvent,
    pub team: Team,
    pub jobs: Vec<Job>,
    pub now: i64,
}

impl Context {
    pub fn job(&self, problem_id: &str) -> Option<&Job> {
        self.jobs.iter().find(|job| job.problem_id == problem_id)
    }
}

#[derive(Debug, Clone)]
pub struct EngineResult {
    pub status: u16,
    pub body: Map<String, Value>,
    pub snapshot: Option<String>,
    pub score: Num,
    pub completed_problems: i64,
    pub score_events: Vec<ScoreEvent>,
}

/// A JSON object from a request, or a 400.
pub fn object(value: Option<&Value>) -> Result<&Map<String, Value>> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| refuse(400, "A JSON object is required."))
}

/// A trimmed, printable, bounded request string.
pub fn text(value: Option<&Value>, label: &str, max: usize) -> Result<String> {
    let input = value.and_then(Value::as_str).unwrap_or("");
    let trimmed = js::trim(input);
    if trimmed.is_empty()
        || js::length(input) > max
        || input.chars().any(|character| character < ' ')
    {
        bail!(
            400,
            "{label} must be a nonempty string of at most {max} characters."
        );
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Ok,
    NotStarted { starts_at: Option<String> },
    Ended { ends_at: Option<String> },
    Locked,
}

impl Gate {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotStarted { .. } => "scoring_not_started",
            Self::Ended { .. } => "scoring_ended",
            Self::Locked => "scoring_locked",
        }
    }
    pub fn to_json(&self) -> Value {
        let mut result = Map::new();
        result.insert("kind".into(), self.kind().into());
        match self {
            Self::NotStarted { starts_at } => {
                js::insert_some(&mut result, "startsAt", starts_at.clone());
            }
            Self::Ended { ends_at } => js::insert_some(&mut result, "endsAt", ends_at.clone()),
            Self::Ok | Self::Locked => {}
        }
        Value::Object(result)
    }
}

/// Scoring is over for good once an event ends, is torn down or is archived.
pub fn scoring_ended(event: &HostedEvent) -> bool {
    matches!(
        event.status,
        EventStatus::Ended | EventStatus::Teardown | EventStatus::Archived
    )
}

/// True once the organizer actually started the event; a never-started event has no play.
pub fn has_started(event: &HostedEvent, now: i64) -> bool {
    !event.awaits_teams && event.starts().is_some_and(|starts| starts <= now)
}

pub fn gate(event: &HostedEvent, now: i64) -> Gate {
    if scoring_ended(event) || event.ends().is_some_and(|ends| ends <= now) {
        return Gate::Ended {
            ends_at: event.ends_at.clone(),
        };
    }
    if event.status != EventStatus::Ready || !has_started(event, now) {
        return Gate::NotStarted {
            starts_at: event.starts_at.clone(),
        };
    }
    if event.scoring_locked {
        Gate::Locked
    } else {
        Gate::Ok
    }
}

pub fn assert_playing(event: &HostedEvent, now: i64) -> Result<()> {
    match gate(event, now) {
        Gate::Ok => Ok(()),
        result => Err(crate::error::refuse_as(409, result.kind(), result.kind())),
    }
}

/// Optional display text must not add runtime requirements to an existing problem.
pub fn organizer_problem_content(metadata: &Map<String, Value>) -> Option<Value> {
    let strings = |value: &Value| -> Option<Value> {
        let items = value.as_array()?;
        items.iter().all(Value::is_string).then(|| value.clone())
    };
    let description = metadata.get("description")?.as_str()?;
    if js::trim(description).is_empty() {
        return None;
    }
    let goals = match metadata.get("learningGoals") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(value) => strings(value)?,
    };
    let english = metadata.get("i18n").and_then(|value| value.get("en"));
    let mut translated = Map::new();
    if let Some(text) = english
        .and_then(|value| value.get("description"))
        .and_then(Value::as_str)
        .filter(|text| !js::trim(text).is_empty())
    {
        translated.insert("description".into(), text.into());
    }
    if let Some(goals) = english
        .and_then(|value| value.get("learningGoals"))
        .and_then(strings)
    {
        translated.insert("learningGoals".into(), goals);
    }
    let mut result = Map::new();
    js::insert_some(
        &mut result,
        "authors",
        project_problem_authors(metadata.get("authors")),
    );
    result.insert("description".into(), description.into());
    result.insert("learningGoals".into(), goals);
    if !translated.is_empty() {
        result.insert("i18n".into(), serde_json::json!({ "en": translated }));
    }
    Some(Value::Object(result))
}

/// Absolute HTTP(S), with no credentials, whitespace or browser URL fixups.
pub fn safe_author_profile_url(value: &str) -> Option<&str> {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))?;
    if rest.is_empty()
        || rest.starts_with('/')
        || value
            .chars()
            .any(|c| c.is_whitespace() || c == '\u{feff}' || c == '\\')
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') || authority.ends_with(':') {
        return None;
    }
    if let Some((_, port)) = authority.rsplit_once(':')
        && port.len() >= 6
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    let valid = url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none();
    valid.then_some(value)
}

/// Copy only public credit fields; malformed links remain plain text credits.
pub fn project_problem_authors(value: Option<&Value>) -> Option<Value> {
    let authors: Vec<Value> = value?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let name = entry
                .get("name")?
                .as_str()
                .filter(|name| !js::trim(name).is_empty())?;
            let mut author = Map::new();
            author.insert("name".into(), name.into());
            let profile = entry.get("profileUrl").and_then(Value::as_str);
            js::insert_some(
                &mut author,
                "profileUrl",
                profile.and_then(safe_author_profile_url),
            );
            Some(Value::Object(author))
        })
        .collect();
    (!authors.is_empty()).then_some(Value::Array(authors))
}
