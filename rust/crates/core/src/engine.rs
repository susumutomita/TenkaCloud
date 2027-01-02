//! What the rules ask of a runtime. Docker, the Simulator and cloud adapters implement the parts
//! they own; [`crate::competition`] dispatches between them by pinned definition kind.

use std::rc::Rc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::battle::HostPlugin;
use crate::error::{Fault, Result, refuse};
use crate::fail;
use crate::js::Num;
use crate::model::{
    Context, EngineResult, Job, JobStatus, LeftOut, Problem, RuntimePorts, SimulatorAuthority,
};
use crate::pinned::Definition;

/// Persists the runtime descriptor before the runtime it names can be created.
pub type Retain<'a> = &'a mut dyn FnMut(Option<String>) -> Result<()>;
/// Fails once the request that asked for a capability is no longer entitled to it.
pub type AssertCurrent = Rc<dyn Fn() -> Result<()>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerCost {
    pub services: u64,
    pub memory_mib: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InternetAccessGrant {
    pub event_id: String,
    pub problem_id: String,
    pub definition_digest: String,
    pub request_ids: Vec<String>,
    pub granted_at: String,
}

#[derive(Debug, Clone)]
pub struct NetworkRetention {
    pub job_id: String,
    pub unit: String,
    pub status: Option<JobStatus>,
    pub error: Option<String>,
}

/// Local adapter seam backed by the existing private host ledger, never a second store.
pub trait NetworkState {
    fn internet_grant(
        &self,
        event_id: &str,
        problem_id: &str,
    ) -> Result<Option<InternetAccessGrant>>;
    fn jobs(&self) -> Result<Vec<Job>>;
    fn retain(&self, updates: &[NetworkRetention]) -> Result<()>;
}

/// The address of one service another team published.
#[derive(Debug, Clone)]
pub struct PublishedTarget {
    pub job: Job,
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedServiceId {
    pub team_id: String,
    pub problem_id: String,
    pub service_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct DeploymentLogOptions {
    pub limit: usize,
    pub next_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwsAccessKind {
    /// The start of the Console, or the page of it that one output of the environment names.
    Console {
        output: Option<String>,
    },
    Cli,
}

/// How long what AWS issues to a participant stays valid, whatever happens here meanwhile.
pub const AWS_SESSION_SECONDS: u32 = 3600;

#[derive(Debug, Clone)]
pub enum ParticipantAwsAccess {
    Console {
        login_url: String,
    },
    /// A `CliCredentialsView`.
    Cli {
        credentials: Value,
    },
}

#[derive(Debug, Clone, Default)]
pub struct GatewayPolicy {
    pub application_routes: bool,
    pub denied_paths: Vec<String>,
}

/// What a team's browser asks of its exercise, once the gateway has let it in.
pub struct SurfaceRequest {
    pub method: &'static str,
    pub path: String,
    pub query: Option<String>,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

pub struct SurfaceAnswer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

/// Asks an exercise that the gateway cannot ask by itself.
#[async_trait(?Send)]
pub trait SurfaceRelay {
    async fn ask(&self, request: SurfaceRequest) -> Result<SurfaceAnswer>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbenchAction {
    Config,
    Starter,
    Inspect,
    Test,
    Prepare,
}

impl WorkbenchAction {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "config" => Self::Config,
            "starter" => Self::Starter,
            "inspect" => Self::Inspect,
            "test" => Self::Test,
            "prepare" => Self::Prepare,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Starter => "starter",
            Self::Inspect => "inspect",
            Self::Test => "test",
            Self::Prepare => "prepare",
        }
    }
}

/// Output of a participant shell, delivered on the host's thread.
pub trait TerminalHandlers {
    fn on_data(&self, chunk: &str);
    fn on_exit(&self, code: Option<i32>);
}

#[async_trait(?Send)]
pub trait TerminalProcess {
    fn write(&self, data: &str) -> Result<()>;
    fn kill(&self);
    /// Resolves once the transport and the process inside the container are gone.
    async fn closed(&self) -> Result<()>;
    /// Whether the shell has a PTY that can be resized.
    fn resizable(&self) -> bool {
        false
    }
    fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Err(Fault::internal("This terminal cannot be resized."))
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProbeOptions {
    pub expect_status: Option<Vec<u16>>,
    pub timeout_ms: Option<u64>,
    pub read_body: bool,
    /// `None` sends GET.
    pub post_body: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ProbeResult {
    pub ok: bool,
    pub status: Option<u16>,
    pub response_time_ms: u64,
    pub body: Option<String>,
    /// The probe itself failed, so the endpoint was not judged. Reported and retried, never scored.
    pub fault: Option<Fault>,
}

#[async_trait(?Send)]
pub trait Probe {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult;
    /// Whether it reaches a host whose URL has an IP address in place of a name.
    fn reaches_addresses(&self) -> bool {
        true
    }
}

/// How a disruption reaches the team's environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActionKind {
    #[default]
    SsmRunCommand,
    LambdaInvoke,
    CfnStackUpdate,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisruptionDispatch {
    pub kind: ActionKind,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_name: Option<String>,
    pub params: Map<String, Value>,
}

/// The concrete instances and pinned deployment generation of one disruption.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisruptionTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulator_authority: Option<SimulatorAuthority>,
    pub job_id: String,
    pub event_id: String,
    pub team_id: String,
    pub stack_id: String,
    pub unit_hash: String,
    pub deployed_at: i64,
    pub account_id: String,
    pub region: String,
    pub role_arn: String,
    /// None where the disruption only takes points and sends no command.
    pub resources: Vec<String>,
    pub inject: DisruptionDispatch,
    pub revert: DisruptionDispatch,
    pub after_seconds: Num,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submission {
    Accepted {
        operation_id: String,
    },
    Rejected {
        reason: String,
    },
    /// The command may still run.
    Unknown {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Pending,
    Completed,
    Failed { reason: String },
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    Found {
        operation_id: String,
    },
    /// Nothing of it is under way any more: it was never carried out, or nobody saw it end. What
    /// takes it back can be sent, and also sent again.
    Settled,
    Unknown {
        reason: String,
    },
}

/// Problems that are applications of this machine and run with their own start command.
#[async_trait(?Send)]
pub trait Applications {
    fn catalog(&self) -> Rc<Vec<Problem>>;
    /// How many environments of a problem can run at once.
    fn maximum_instances(&self, definition: &Definition) -> Result<usize>;
    fn progress(&self, job: &Job) -> Option<String>;
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()>;
    async fn recover(&self, job: &Job) -> Result<()>;
    /// Ends the application. It keeps no state between two starts.
    async fn stop(&self, job: &Job) -> Result<()>;
    async fn deployment_logs(&self, job: &Job, options: &DeploymentLogOptions) -> Result<Value>;
}

#[async_trait(?Send)]
pub trait DisruptionAdapter {
    /// Whether new events can be disrupted this way.
    fn runs(&self, kind: ActionKind) -> bool;
    async fn submit(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        assert_current: AssertCurrent,
    ) -> Submission;
    async fn observe(&self, target: &DisruptionTarget, operation_id: &str) -> Observation;
    async fn discover(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        sent_at: i64,
    ) -> Discovery;
}

/// The local Simulator a connection deploys to; safe to show to organizers.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimulatorDescriptor {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    pub aws_account_id: String,
    pub bootstrap_role_name: String,
    pub region: String,
}

/// One explicit external connection; only safe descriptors may reach organizer APIs.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthorityDescriptor {
    pub authority_id: String,
    pub generation: i64,
    pub region: String,
    pub aws_account_id: String,
    pub bootstrap_role_name: String,
}

/// Supplied only when the host starts with AWS enabled; tests inject a local verifier.
#[async_trait(?Send)]
pub trait AccountConnection {
    fn authorities(&self) -> Option<Vec<AuthorityDescriptor>> {
        None
    }
    /// Whether accounts must name one of several explicit authorities.
    fn selects_authority(&self) -> bool {
        false
    }
    fn select_authority(&self, _binding: &SimulatorAuthority) -> Result<Rc<dyn AccountConnection>> {
        Err(crate::model::authority_unavailable())
    }
    fn simulator(&self) -> Option<SimulatorDescriptor> {
        None
    }
    fn region(&self) -> &str;
    fn operator_account_id(&self) -> &str;
    fn external_id(&self) -> &str;
    /// Whether it knows a page of AWS where the owner of an account creates the role with a click.
    fn opens_setup(&self) -> bool {
        false
    }
    /// The address of that page with everything filled in. It works for an hour at most. With
    /// `accounts` it creates the role in each of them, from the management account of their
    /// organization in AWS.
    async fn setup(&self, _role_name: &str, _accounts: Option<&[String]>) -> Result<String> {
        fail!("This connection opens no page to create a role.")
    }
    async fn verify(&self, account_id: &str, role_name: &str) -> Result<()>;
}

/// Preconfigured dedicated WireGuard ingress; it admits only pinned peers of running jobs.
pub trait VpnAuthorizer {
    fn authorize(&self, socket_address: &str, event_id: &str, team_id: &str) -> Result<()>;
}

/// Optional members of the TypeScript interface are capability queries here: a method whose
/// `supports_*`/`Option` answer is negative is never called by the rules.
#[async_trait(?Send)]
pub trait RuntimeEngine {
    /// Check a retained local container on Continue. Engines without Docker do not offer it.
    async fn container_running(&self, _job: &Job) -> Result<bool> {
        Ok(true)
    }
    /// Report a live outage only for an active local container challenge.
    async fn docker_unreachable(&self) -> bool {
        false
    }
    fn catalog(&self) -> Rc<Vec<Problem>>;
    fn catalog_warnings(&self) -> Vec<String> {
        Vec::new()
    }
    /// The problems of its catalog that cannot be chosen here.
    fn omitted_details(&self, _id: &str) -> Option<&Value> {
        None
    }
    fn left_out(&self) -> Vec<LeftOut> {
        Vec::new()
    }
    fn supports_on_demand(&self) -> bool {
        false
    }
    fn has_aws(&self) -> bool {
        false
    }
    /// Decided by the definition alone, so slot allocation still works for retained jobs of absent
    /// runtimes.
    fn requires_gateway(&self, _definition: &Definition) -> Result<bool> {
        Ok(true)
    }
    /// Host ports the problem would publish at `offset`, so a slot can be probed before use.
    fn host_ports(
        &self,
        _definition: &Definition,
        _offset: i64,
        _runtime_ports: Option<&RuntimePorts>,
    ) -> Result<Vec<u16>> {
        Ok(Vec::new())
    }
    /// Host ports the pinned problem declares, before any remapping: unique and ascending.
    fn declared_ports(&self, _definition: &Definition) -> Result<Vec<u16>> {
        Ok(Vec::new())
    }
    /// `None` when this host cannot account for container memory.
    fn container_cost(&self, _definition: &Definition) -> Result<Option<ContainerCost>> {
        Ok(None)
    }

    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()>;
    async fn recover(&self, job: &Job) -> Result<()>;
    /// Remove the environment's containers and volumes (teardown).
    async fn stop(&self, job: &Job) -> Result<()>;
    /// Halt a running environment's containers, keeping them and their data.
    async fn pause(&self, job: &Job) -> Result<()>;
    /// Restart a halted or running environment in place and wait until it is reachable.
    async fn resume(&self, job: &Job) -> Result<()>;
    /// For organizers: how far a start that is still running has come.
    fn start_progress(&self, _job: &Job) -> Option<String> {
        None
    }
    /// How many environments of a problem can run at once; `None` when there is no limit.
    fn maximum_instances(&self, _definition: &Definition) -> Result<Option<usize>> {
        Ok(None)
    }

    /// `{ problems: [...] }` for the context's problems, before the host's own projection.
    async fn view(&self, context: &Context) -> Result<Map<String, Value>>;
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult>;
    async fn hint(
        &self,
        context: &Context,
        problem_id: &str,
        hint_id: &str,
    ) -> Result<EngineResult>;
    fn supports_evaluate(&self) -> bool {
        false
    }
    /// Read the running exercise's verdict without recording scores or participant progress.
    async fn evaluate(&self, _job: &Job, _submission: &str) -> Result<bool> {
        Err(refuse(
            409,
            "This runtime does not support external scoring.",
        ))
    }

    /// Only an engine with a checkpoint-aware verifier may judge multipart submissions.
    async fn evaluate_checkpoint(
        &self,
        _job: &Job,
        _submission: &str,
        _checkpoint: &str,
    ) -> Result<bool> {
        Err(refuse(
            409,
            "This runtime does not support checkpoint evaluation.",
        ))
    }

    /// The loopback origin of the exercise's own Web entry.
    fn surface(&self, job: &Job) -> Result<String>;
    /// Every named entry; `None` means only `Web` at [`RuntimeEngine::surface`].
    fn surfaces(&self, _job: &Job) -> Result<Option<Vec<(String, String)>>> {
        Ok(None)
    }
    fn gateway_policy(&self, _job: &Job) -> Result<Option<GatewayPolicy>> {
        Ok(None)
    }
    /// How the gateway reaches the surface; `None` means by itself, over the loopback.
    fn surface_relay(&self, _job: &Job) -> Result<Option<Rc<dyn SurfaceRelay>>> {
        Ok(None)
    }

    fn terminal_supported(&self, _job: &Job) -> Result<bool> {
        Ok(false)
    }
    async fn open_terminal(
        &self,
        _job: &Job,
        _handlers: Rc<dyn TerminalHandlers>,
        _assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        Err(Fault::internal("Terminal runtime is unavailable."))
    }
    fn supports_workbench(&self) -> bool {
        false
    }
    async fn workbench(
        &self,
        _job: &Job,
        _action: WorkbenchAction,
        _body: Option<&Value>,
    ) -> Result<Value> {
        Err(Fault::Workbench(
            crate::error::WorkbenchFailure::NotSupported,
        ))
    }

    /// Refuses a ledger whose environments this host may not run.
    fn bind_network_state(&self, _state: Rc<dyn NetworkState>) -> Result<()> {
        Ok(())
    }
    /// `{ available, reason? }`; `None` when this runtime has no isolated network adapter.
    fn internet_access_availability(&self) -> Option<Value> {
        None
    }
    fn check_internet_access(&self, _addresses: &[String]) -> Result<()> {
        Err(Fault::internal(
            "Internet exceptions need the isolated native network adapter.",
        ))
    }
    fn supports_internet_updates(&self) -> bool {
        false
    }
    /// Persists the approval or revocation while no packet permission contradicts it.
    async fn update_internet_access(
        &self,
        _event_id: &str,
        _problem_id: &str,
        persist: &dyn Fn() -> Result<()>,
        _revoke: bool,
    ) -> Result<()> {
        persist()
    }
    fn network_requirement(&self, _definition: &Definition) -> Result<Option<i64>> {
        Ok(None)
    }
    fn network_supported(&self, _job: &Job) -> Result<bool> {
        Ok(false)
    }
    /// A `CompetitionNetworkView`.
    async fn network_view(&self, _context: &Context, _problem_id: &str) -> Result<Value> {
        Err(Fault::internal("Competition networks are unavailable."))
    }
    fn supports_network_publication(&self) -> bool {
        false
    }
    async fn publish_network_service(
        &self,
        _context: &Context,
        _problem_id: &str,
        _service_id: &str,
        _published: bool,
    ) -> Result<()> {
        Err(Fault::internal("Competition networks are unavailable."))
    }
    fn supports_published_web(&self) -> bool {
        false
    }
    async fn published_web_target(
        &self,
        _context: &Context,
        _own_problem_id: &str,
        _target: &PublishedServiceId,
    ) -> Result<PublishedTarget> {
        Err(refuse(404, "Public Web access is unavailable."))
    }
    fn audits_networks(&self) -> bool {
        false
    }
    async fn audit_networks(&self) -> Result<()> {
        Ok(())
    }
    async fn drain_network_checks(&self) -> Result<()> {
        Ok(())
    }
    async fn close_transports(&self) -> Result<()> {
        Ok(())
    }

    fn coordination_plugin(&self, _problem: &Problem) -> Result<Rc<dyn HostPlugin>> {
        Err(refuse(503, "Coordination runtime is unavailable."))
    }

    fn disruption_adapter(&self) -> Option<Rc<dyn DisruptionAdapter>> {
        None
    }
    /// Whether disruptions must wait for this deployment's initial guest readiness.
    fn requires_guest_readiness(&self, _job: &Job) -> Result<bool> {
        Ok(false)
    }
    /// A job-specific uptime probe; `None` keeps the public HTTP probe.
    fn uptime_probe(&self, _job: &Job) -> Result<Option<Rc<dyn Probe>>> {
        Ok(None)
    }
    /// What an output of the job's environment says now, or the parameter that it names.
    async fn current_output(&self, _job: &Job, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }
    /// Access to the job's environment that ends by `until`.
    async fn participant_aws_access(
        &self,
        _kind: AwsAccessKind,
        _job: &Job,
        _until: i64,
        _assert_current: AssertCurrent,
    ) -> Result<ParticipantAwsAccess> {
        Err(crate::error::refuse_as(
            503,
            "AWS access is not configured on this host.",
            "aws_not_configured",
        ))
    }
    /// A `DeploymentLogPage`: `{ cursor, entries, nextToken?, error? }`.
    async fn deployment_logs(
        &self,
        _context: &Context,
        _job_id: &str,
        _options: &DeploymentLogOptions,
    ) -> Result<Value> {
        Ok(serde_json::json!({ "cursor": "", "entries": [] }))
    }
}
