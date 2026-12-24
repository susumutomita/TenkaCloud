//! Gateway slots, durable runtime port plans and the on-demand container budget.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{Value, json};

use crate::api::ApiRequest;
use crate::engine::RuntimeEngine;
use crate::error::Result;
use crate::model::definition_kind;
use crate::model::{DefinitionKind, HostedEvent, Job, JobOperation, JobStatus, RuntimePorts};
use crate::pinned::Definition;
use crate::platform::Platform;
use crate::{bail, fail};

/// Host-port distance between two runtime slots; slot `n` uses offset `n * SLOT_STRIDE`.
pub const SLOT_STRIDE: i64 = 1000;
/// Local hosting runs at most this many team/problem environments at once.
pub const MAX_JOBS: usize = 40;
pub const MAX_EVENT_JOBS: usize = 512;
/// Default exercise-gateway range: one port per runtime slot.
pub const DEFAULT_GATEWAY_PORTS: &str = "5200-5239";

/// The organizer-visible TCP range exercise gateways listen on. Slot `n` (1-based) always uses
/// `start + n - 1`, so a port printed at startup stays the same across restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

pub const DEFAULT_RUNTIME_PORTS: PortRange = PortRange {
    start: 20_000,
    end: 60_999,
};

impl PortRange {
    pub fn parse_gateway(raw: &str) -> Result<Self> {
        let port = |text: &str| -> Option<u16> {
            let shaped = (4..=5).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
            shaped.then(|| text.parse().ok()).flatten()
        };
        let range = raw
            .split_once('-')
            .and_then(|(start, end)| Some((port(start)?, port(end)?)));
        match range {
            Some((start, end)) if start >= 1024 && end >= start => Ok(Self { start, end }),
            _ => {
                fail!("--gateway-ports must be a range such as 5200-5239 within 1024-65535.")
            }
        }
    }
    pub fn slots(self) -> i64 {
        (i64::from(self.end) - i64::from(self.start) + 1).min(MAX_JOBS as i64)
    }
    pub fn contains(self, port: u16) -> bool {
        (self.start..=self.end).contains(&port)
    }
    /// The fixed gateway port of the environment deployed at runtime offset `offset`.
    pub fn port(self, offset: i64) -> Result<u16> {
        if offset % SLOT_STRIDE != 0 || !(1..=self.slots()).contains(&(offset / SLOT_STRIDE)) {
            bail!(
                409,
                "Runtime slot {} has no exercise gateway port in {self}. Restart the host with a wider --gateway-ports range.",
                crate::js::number(offset as f64 / SLOT_STRIDE as f64)
            );
        }
        u16::try_from(i64::from(self.start) + offset / SLOT_STRIDE - 1)
            .map_err(|_| crate::error::Fault::internal("Gateway port is out of range."))
    }
}

impl std::fmt::Display for PortRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.start == self.end {
            write!(formatter, "{}", self.start)
        } else {
            write!(formatter, "{}-{}", self.start, self.end)
        }
    }
}

/// New dense-port jobs lease a gateway only while active; older jobs retain their fixed offset.
pub fn gateway_offset(job: &Job) -> i64 {
    if job.runtime_ports.is_some() {
        job.gateway_slot.unwrap_or(0) * SLOT_STRIDE
    } else {
        job.offset
    }
}

/// Ports no runtime may be assigned.
#[derive(Debug, Clone, Default)]
pub struct PortConstraints {
    /// Ports owned by other retained jobs, including stopped and cleanup-pending jobs.
    pub reserved: BTreeSet<u16>,
    pub gateway: Option<PortRange>,
    pub listeners: Vec<u16>,
}

impl PortConstraints {
    fn blocks(&self, port: u16) -> bool {
        self.reserved.contains(&port)
            || self.listeners.contains(&port)
            || self.gateway.is_some_and(|range| range.contains(port))
    }
}

/// Validates a persisted map against the pinned problem's declared host ports.
pub fn validate_runtime_ports(
    declared: &[u16],
    ports: &RuntimePorts,
    constraints: &PortConstraints,
) -> Result<BTreeMap<u16, u16>> {
    if ports.len() != declared.len()
        || declared
            .iter()
            .any(|port| !ports.contains_key(&port.to_string()))
    {
        fail!("Runtime port map must contain exactly the declared Compose host ports.");
    }
    let mut targets = HashSet::new();
    let mut result = BTreeMap::new();
    for source in declared {
        let target = ports[&source.to_string()];
        if !DEFAULT_RUNTIME_PORTS.contains(target) {
            fail!("Runtime port target for {source} is outside the configured range.");
        }
        if !targets.insert(target) || constraints.blocks(target) {
            fail!("Runtime port target {target} is duplicated or belongs to another listener/job.");
        }
        result.insert(*source, target);
    }
    Ok(result)
}

/// Plans an entire batch without mutating durable state; a failure returns no partial plan. The
/// caller serializes snapshot → allocate → persist host-wide before starting any container.
pub async fn allocate_runtime_ports(
    platform: &dyn Platform,
    host: &str,
    requests: &[(String, Vec<u16>)],
    constraints: &PortConstraints,
) -> Result<BTreeMap<String, RuntimePorts>> {
    let mut ordered: Vec<&(String, Vec<u16>)> = requests.iter().collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    let mut result = BTreeMap::new();
    let mut candidate = DEFAULT_RUNTIME_PORTS.start;
    for (job_id, declared) in ordered {
        let mut assigned = RuntimePorts::new();
        for source in declared {
            while candidate <= DEFAULT_RUNTIME_PORTS.end
                && (constraints.blocks(candidate)
                    || !platform.ports_free(vec![candidate], host.to_owned()).await)
            {
                candidate += 1;
            }
            if candidate > DEFAULT_RUNTIME_PORTS.end {
                fail!("Runtime port allocation exhausted; no assignments have been committed.");
            }
            assigned.insert(source.to_string(), candidate);
            candidate += 1;
        }
        if job_id.is_empty() || result.insert(job_id.clone(), assigned).is_some() {
            fail!("Runtime allocation requires unique, nonempty job IDs.");
        }
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerLimits {
    pub per_team: usize,
    pub global: usize,
    pub memory_mib: u64,
}

impl Default for ContainerLimits {
    fn default() -> Self {
        Self {
            per_team: 3,
            global: 12,
            memory_mib: 4096,
        }
    }
}

pub fn on_demand_container(event: &HostedEvent, definition: &Definition) -> Result<bool> {
    Ok(event.on_demand() && definition_kind(definition)? == DefinitionKind::Compose)
}

pub fn active_container(job: &Job) -> Result<bool> {
    let active = matches!(job.status, JobStatus::InProgress | JobStatus::Complete)
        || (job.unit.is_some() && !matches!(job.status, JobStatus::Stopped | JobStatus::Deleted));
    Ok(active && job.kind()? == DefinitionKind::Compose)
}

pub fn valid_problem_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 128
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub fn empty_object(body: Option<&Value>) -> bool {
    match body {
        None | Some(Value::Null) => true,
        Some(Value::Object(map)) => map.is_empty(),
        Some(_) => false,
    }
}

/// `(problemId, start)` of one participant container request.
pub fn parse_container_request(request: &ApiRequest) -> Result<(String, bool)> {
    let parsed = request
        .path
        .strip_prefix("/portal/me/problems/")
        .and_then(|rest| rest.split_once("/container/"))
        .and_then(|(problem, action)| match action {
            "start" => Some((problem, true)),
            "stop" => Some((problem, false)),
            _ => None,
        })
        .filter(|(problem, _)| valid_problem_id(problem));
    let Some((problem, start)) = parsed.filter(|_| request.method == "POST") else {
        bail!(404, "Unknown container operation.");
    };
    if !request.query.is_empty() || !empty_object(request.body.as_ref()) {
        bail!(
            400,
            "Container operations accept no target selectors or options."
        );
    }
    Ok((problem.to_owned(), start))
}

pub fn assert_container_budget(
    jobs: &[Job],
    target: &Job,
    engine: &dyn RuntimeEngine,
    limits: ContainerLimits,
) -> Result<()> {
    let mut active = Vec::new();
    for job in jobs {
        if job.job_id != target.job_id && active_container(job)? {
            active.push(job);
        }
    }
    if active
        .iter()
        .filter(|job| job.team_id == target.team_id)
        .count()
        >= limits.per_team
    {
        bail!(409, "team_container_limit" => "Your team can run {} local environments at once. Stop one to preserve its state before starting another.", limits.per_team);
    }
    if active.len() >= limits.global {
        bail!(409, "host_container_limit" => "The host's active local environment limit has been reached. Try again after an environment is stopped.");
    }
    if active.iter().any(|job| job.runtime_ports.is_none()) {
        bail!(409, "host_container_limit" => "An older unbounded local environment is running. Ask the organizer to stop it before using the resource budget.");
    }
    active.push(target);
    let mut memory = 0;
    for job in active {
        let Some(cost) = engine.container_cost(&job.definition)? else {
            bail!(503, "Container resource accounting is unavailable.");
        };
        memory += cost.memory_mib;
    }
    if memory > limits.memory_mib {
        bail!(409, "host_container_memory_limit" => "Starting this problem would exceed the host's {} MiB container memory budget. Stop an environment or ask the organizer to review the budget.", limits.memory_mib);
    }
    Ok(())
}

/// What the participant sees of one on-demand environment.
pub fn container_session(job: &Job) -> Value {
    if job.operation == Some(JobOperation::Stop) {
        return json!({ "status": "stopping" });
    }
    if job.operation == Some(JobOperation::Restart) || job.status == JobStatus::InProgress {
        return json!({ "status": "starting" });
    }
    match job.status {
        JobStatus::Complete => json!({ "status": "running" }),
        JobStatus::Failed => {
            let mut result = crate::object!({ "status": "error" });
            if let Some(diagnostic) = &job.diagnostic {
                result.insert(
                    "diagnostic".into(),
                    json!({
                        "reference": diagnostic.reference,
                        "operation": diagnostic.operation,
                        "problemId": job.problem_id,
                    }),
                );
            }
            result.insert("error".into(), "The environment operation failed. Its retained data was not reset; retry or ask the organizer to inspect it.".into());
            Value::Object(result)
        }
        _ => json!({ "status": "stopped" }),
    }
}
