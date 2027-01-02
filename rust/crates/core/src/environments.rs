//! Team environments: port ownership, deployment, single-environment operations, recovery and
//! teardown. A runtime's descriptor is stored before the runtime exists and cleared only after
//! its cleanup succeeded.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::coordination::assert_roster;
use crate::domain::{EventWork, HostingDomain, valid_identifier};
use crate::error::{Fault, Result, refuse, refuse_as};
use crate::js::{iso, parse_date, truncate};
use crate::model::{
    DefinitionKind, Diagnostic, EventStatus, FailedOperation, HostedEvent, Job, JobOperation,
    JobStatus, Problem, Team, assert_playing, definition_kind,
};
use crate::pinned::Definition;
use crate::platform::identifier;
use crate::ports::{
    MAX_JOBS, PortConstraints, PortRange, SLOT_STRIDE, allocate_runtime_ports,
    assert_container_budget, container_session, gateway_offset, on_demand_container,
    parse_container_request, validate_runtime_ports,
};
use crate::store::OrganizerPermission;
use crate::{bail, fail};

const SLOT_QUEUE: &str = "runtime-slots";
const LOOPBACK: &str = "127.0.0.1";
/// That are made at the same time.
const MAX_STACKS: usize = 32;

/// What goes on, or exists, whether or not this host does.
#[derive(Debug, Default, Clone)]
pub struct Unfinished {
    /// The names of the events whose environments are deployed or whose answers are scored.
    pub events: Vec<String>,
    /// How many environments exist outside the database.
    pub environments: usize,
}

impl Unfinished {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.environments == 0
    }
}

/// What [`HostingDomain::stop_local_environments`] left behind.
#[derive(Debug, Default, Clone)]
pub struct LocalStop {
    pub stopped: usize,
    /// Docker environments that may still be running.
    pub failed: Vec<Job>,
    /// Stacks, which a local stop never touches.
    pub cloud: usize,
}

/// `deployments/<jobId>/stop|restart` (POST) and `deployments/<jobId>` (DELETE).
pub(crate) fn job_operation<'a>(
    method: &str,
    parts: &[&'a str],
) -> Option<(&'a str, JobOperation)> {
    match (method, parts) {
        ("DELETE", ["deployments", job]) => Some((job, JobOperation::Teardown)),
        ("POST", ["deployments", job, "stop"]) => Some((job, JobOperation::Stop)),
        ("POST", ["deployments", job, "restart"]) => Some((job, JobOperation::Restart)),
        _ => None,
    }
}

/// Explicit, explained refusals: the host console disables the same combinations.
fn assert_job_operation(event: &HostedEvent, job: &Job, operation: JobOperation) -> Result<()> {
    use EventStatus::{Archived, Deploying, Ended, Ready};
    match operation {
        JobOperation::Teardown => {
            if event.status == Archived {
                bail!(409, "Teardown is disabled for archived events.");
            }
            if job.status == JobStatus::Deleted {
                bail!(409, "This environment has already been removed.");
            }
        }
        JobOperation::Stop => {
            if !job.kind()?.pausable() {
                bail!(
                    409,
                    "This environment cannot be paused. Tear it down instead."
                );
            }
            if !matches!(event.status, Deploying | Ready | Ended) {
                bail!(409, "Environments of this event can no longer be stopped.");
            }
            if job.status != JobStatus::Complete {
                bail!(409, "Only a running environment can be stopped.");
            }
        }
        JobOperation::Restart => {
            if !matches!(event.status, Deploying | Ready) {
                bail!(
                    409,
                    "Environments can be restarted only while the event is being prepared or is ready."
                );
            }
            let settled = matches!(
                job.status,
                JobStatus::Complete | JobStatus::Stopped | JobStatus::Failed | JobStatus::Deleted
            );
            if !settled {
                bail!(
                    409,
                    "This environment is still changing; wait for it to settle."
                );
            }
        }
    }
    Ok(())
}

/// A running or organizer-stopped environment is never redeployed by the event-level action:
/// that would discard a stopped team's data.
fn deploys(previous: Option<&Job>, failed_only: bool) -> bool {
    let status = previous.map(|job| job.status);
    if failed_only {
        return status == Some(JobStatus::Failed);
    }
    !matches!(status, Some(JobStatus::Complete | JobStatus::Stopped))
}

fn succeed(job: &mut Job, status: JobStatus) {
    job.status = status;
    job.error = None;
    job.diagnostic = None;
    job.removing_since = None;
}

/// Ports and gateway slots.
impl HostingDomain {
    pub(crate) fn slots(&self) -> i64 {
        self.settings
            .gateway_ports
            .map_or(MAX_JOBS as i64, PortRange::slots)
    }

    async fn gateway_free(&self, offset: i64) -> Result<bool> {
        let Some(range) = self.settings.gateway_ports else {
            return Ok(true);
        };
        let port = vec![range.port(offset)?];
        Ok(self
            .platform
            .ports_free(port, self.settings.gateway_hostname.clone())
            .await)
    }

    /// Whether every host port a slot needs is free: the problem's published ports on loopback
    /// (where Compose binds them) and its exercise gateway on the gateways' listen address.
    async fn slot_free(&self, definition: &Definition, offset: i64) -> Result<bool> {
        let needed = self.engine.host_ports(definition, offset, None)?;
        let dense = |job: &Job| {
            job.status != JobStatus::Deleted
                && job
                    .runtime_ports
                    .iter()
                    .flatten()
                    .any(|(_, port)| needed.contains(port))
        };
        if self.store.all_jobs()?.iter().any(dense) {
            return Ok(false);
        }
        let free = needed.is_empty()
            || self
                .platform
                .ports_free(needed.clone(), LOOPBACK.to_owned())
                .await;
        Ok(free && self.gateway_free(offset).await?)
    }

    /// Named in the refusal so the range can be widened.
    pub(crate) fn assert_gateway_capacity(&self, environments: usize) -> Result<()> {
        if let Some(range) = self.settings.gateway_ports
            && environments as i64 > range.slots()
        {
            bail!(
                422,
                "This event needs {environments} exercise gateway ports, but --gateway-ports {range} provides {}. Restart the host with a wider --gateway-ports range.",
                range.slots()
            );
        }
        Ok(())
    }

    /// The gateway range must not overlap any runtime port a supported problem publishes in any
    /// slot; otherwise a gateway and a team's exercise would compete for one port.
    pub fn assert_gateway_range(&self) -> Result<()> {
        self.assert_catalog_gateway_range(&self.offered_problems())
    }

    pub(crate) fn assert_catalog_gateway_range(&self, problems: &[Problem]) -> Result<()> {
        let Some(range) = self.settings.gateway_ports else {
            return Ok(());
        };
        let listener = self
            .settings
            .listener_ports
            .iter()
            .find(|port| range.contains(**port));
        if let Some(listener) = listener {
            fail!(
                "--gateway-ports {range} overlaps listener port {listener}. Choose a separate range."
            );
        }
        for problem in problems {
            for slot in 1..=MAX_JOBS as i64 {
                let offset = slot * SLOT_STRIDE;
                let ports = self.engine.host_ports(&problem.definition, offset, None)?;
                if let Some(port) = ports.into_iter().find(|port| range.contains(*port)) {
                    fail!(
                        "--gateway-ports {range} overlaps port {port} that {} publishes for runtime slot {slot}. Choose a range such as 5200-5239.",
                        problem.problem_id
                    );
                }
            }
        }
        Ok(())
    }

    /// Offsets recorded for live jobs in this database, optionally ignoring one job.
    fn recorded_offsets(&self, except: Option<&str>) -> Result<HashSet<i64>> {
        let mut offsets = HashSet::new();
        for job in self.store.all_jobs()? {
            if job.status != JobStatus::Deleted
                && Some(job.job_id.as_str()) != except
                && self.engine.requires_gateway(&job.definition)?
            {
                offsets.insert(gateway_offset(&job));
            }
        }
        Ok(offsets)
    }

    /// The lowest free port block whose host ports are actually unbound. SQLite only knows this
    /// host's own jobs; an unrelated process, another data directory's containers or a lazily
    /// allocated exercise gateway can hold a block that no recorded job owns.
    async fn free_slot(&self, definition: &Definition, occupied: &mut HashSet<i64>) -> Result<i64> {
        if !self.engine.requires_gateway(definition)? {
            return Ok(0);
        }
        for slot in 1..=self.slots() {
            let offset = slot * SLOT_STRIDE;
            if !occupied.contains(&offset) && self.slot_free(definition, offset).await? {
                occupied.insert(offset);
                return Ok(offset);
            }
        }
        Err(refuse(
            422,
            "No free runtime port blocks. Tear down another event or stop the processes holding the local ports.",
        ))
    }

    /// Called inside the slot queue; the caller persists this entire plan before any start.
    async fn allocate_demand_ports(&self, jobs: &mut [&mut Job]) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let replacing: HashSet<String> = jobs.iter().map(|job| job.job_id.clone()).collect();
        let mut constraints = PortConstraints {
            reserved: BTreeSet::new(),
            gateway: self.settings.gateway_ports,
            listeners: self.settings.listener_ports.clone(),
        };
        for job in self.store.all_jobs()? {
            if job.status != JobStatus::Deleted && !replacing.contains(&job.job_id) {
                constraints.reserved.extend(self.runtime_ports(&job)?);
            }
        }
        let requests = jobs
            .iter()
            .map(|job| {
                Ok((
                    job.job_id.clone(),
                    self.engine.declared_ports(&job.definition)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut plan =
            allocate_runtime_ports(&*self.platform, LOOPBACK, &requests, &constraints).await?;
        for job in jobs {
            let Some(ports) = plan.remove(&job.job_id) else {
                fail!("Incomplete runtime allocation.");
            };
            job.runtime_ports = Some(ports);
            job.offset = 0;
        }
        Ok(())
    }

    fn runtime_ports(&self, job: &Job) -> Result<Vec<u16>> {
        self.engine
            .host_ports(&job.definition, job.offset, job.runtime_ports.as_ref())
    }

    async fn demand_gateway_slot(&self, job: &Job) -> Result<i64> {
        let mut occupied = HashSet::new();
        for other in self.store.all_jobs()? {
            if other.job_id != job.job_id
                && other.status != JobStatus::Deleted
                && self.engine.requires_gateway(&other.definition)?
            {
                let slot = match other.runtime_ports {
                    Some(_) => other.gateway_slot,
                    None => Some(other.offset / SLOT_STRIDE),
                };
                occupied.extend(slot);
            }
        }
        let slots = self.slots();
        let kept = job.gateway_slot.filter(|slot| (1..=slots).contains(slot));
        if let Some(slot) = kept.filter(|slot| !occupied.contains(slot)) {
            return Ok(slot);
        }
        for slot in 1..=slots {
            if !occupied.contains(&slot) && self.gateway_free(slot * SLOT_STRIDE).await? {
                return Ok(slot);
            }
        }
        Err(refuse_as(
            409,
            "No active exercise gateway is free. Stop an environment or ask the organizer to check local ports.",
            "host_container_limit",
        ))
    }

    /// Port ownership recorded in SQLite must be disjoint before anything is adopted.
    fn validate_runtime_reservations(&self) -> Result<()> {
        let mut jobs = self.store.all_jobs()?;
        jobs.retain(|job| job.status != JobStatus::Deleted);
        if jobs.iter().all(|job| job.runtime_ports.is_none()) {
            return Ok(());
        }
        let mut owned = HashSet::new();
        for job in &jobs {
            for port in self.runtime_ports(job)? {
                if !owned.insert(port) {
                    fail!(
                        "Durable runtime port ownership overlaps another job; refusing recovery."
                    );
                }
            }
        }
        let constraints = PortConstraints {
            reserved: BTreeSet::new(),
            gateway: self.settings.gateway_ports,
            listeners: self.settings.listener_ports.clone(),
        };
        for job in &jobs {
            if let Some(ports) = &job.runtime_ports {
                let declared = self.engine.declared_ports(&job.definition)?;
                validate_runtime_ports(&declared, ports, &constraints)?;
            }
        }
        Ok(())
    }
}

/// On-demand environments: participants start and stop their own.
impl HostingDomain {
    async fn prepare_demand_start(&self, job: &mut Job) -> Result<()> {
        let limits = self.settings.container_limits;
        assert_container_budget(&self.store.all_jobs()?, job, &*self.engine, limits)?;
        if job.unit.is_none() {
            self.allocate_demand_ports(&mut [&mut *job]).await?;
        }
        job.gateway_slot = Some(self.demand_gateway_slot(job).await?);
        Ok(())
    }

    fn accept_demand(&self, mut job: Job, start: bool) -> Result<ApiResponse> {
        job.diagnostic = None;
        job.operation = Some(if start {
            JobOperation::Restart
        } else {
            JobOperation::Stop
        });
        if start {
            job.status = JobStatus::InProgress;
        }
        self.store.transaction(|| self.store.put_job(&job))?;
        let id = job.job_id.clone();
        self.work_on(&job, move |host| async move {
            host.run_demand_operation(&id, start).await
        });
        Ok(ApiResponse::new(
            202,
            json!({ "jobId": job.job_id, "containerSession": container_session(&job) }),
        ))
    }

    /// Runs accepted work on one environment, which stays busy until the work ends.
    fn work_on<F: Future<Output = Result<()>> + 'static>(
        &self,
        job: &Job,
        work: impl FnOnce(Rc<Self>) -> F + 'static,
    ) {
        if self.shared() {
            return;
        }
        let id = job.job_id.clone();
        self.busy_jobs
            .borrow_mut()
            .insert(id.clone(), job.event_id.clone());
        self.track(&job.event_id, |host| async move {
            let result = work(Rc::clone(&host)).await;
            host.busy_jobs.borrow_mut().remove(&id);
            result
        });
    }

    pub(crate) async fn participant_container(&self, request: &ApiRequest) -> Result<ApiResponse> {
        self.serial(SLOT_QUEUE, async {
            let (problem_id, start) = parse_container_request(request)?;
            let team = self.store.authenticate_team(&request.token)?;
            let event = self.current_event(&team.event_id)?;
            assert_playing(&event, self.now())?;
            self.assert_progress(&team, &problem_id)?;
            let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
            let job = jobs.into_iter().find(|job| job.problem_id == problem_id);
            let Some(mut job) = job.filter(|job| job.runtime_ports.is_some()) else {
                return Err(no_demand_environment());
            };
            if !on_demand_container(&event, &job.definition)? {
                return Err(no_demand_environment());
            }
            let busy = self.event_work(&event.event_id)?.is_some()
                || self.changing(&job)
                || job.operation.is_some();
            if crate::rules::hosting::already_in_state(job.status, busy, start)? {
                // A daemon restart can stop an owned container without notifying the host.
                // A failed query must never be treated as permission to replace it.
                if start
                    && event.local_play
                    && self.settings.local_play
                    && !self.shared()
                    && job.unit.is_some()
                    && job.deployed_at.is_some()
                    && !self.engine.container_running(&job).await?
                {
                    let current = self.store.authenticate_team(&request.token)?;
                    if current.team_id != team.team_id || current.event_id != team.event_id {
                        bail!(403, "Team ownership changed.");
                    }
                    let current_event = self.current_event(&event.event_id)?;
                    self.require_local_play(&current_event)?;
                    assert_playing(&current_event, self.now())?;
                    self.assert_progress(&current, &problem_id)?;
                    self.assert_idle(&event.event_id)?;
                    if self.changing(&job) || self.store.job(&job.job_id)? != job {
                        bail!(409, "The environment changed. Try again.");
                    }
                    return self.accept_demand(job, true);
                }
                return Ok(ApiResponse::ok(json!({
                    "jobId": job.job_id,
                    "containerSession": container_session(&job),
                })));
            }
            if start {
                self.prepare_demand_start(&mut job).await?;
            } else if job.unit.is_none() {
                bail!(409, "This environment has no runtime to stop.");
            }
            // Port probes await the OS. Recheck ownership/key/event/gate before a mutation.
            let current = self.store.authenticate_team(&request.token)?;
            if current.team_id != team.team_id {
                bail!(403, "Team ownership changed.");
            }
            assert_playing(&self.current_event(&team.event_id)?, self.now())?;
            self.assert_progress(&current, &problem_id)?;
            self.accept_demand(job, start)
        })
        .await
    }

    async fn restore_demand_runtime(&self, job: &mut Job) -> Result<()> {
        if job.unit.is_some() && job.deployed_at.is_some() {
            self.engine.resume(job).await?;
            return self.keep_retained_unit(job);
        }
        // A first start that never became playable can leave partial resources. Retain ownership
        // until cleanup succeeds; never take this path for a played generation.
        self.discard_runtime(job).await?;
        self.start_runtime(job).await?;
        job.deployed_at = Some(self.now());
        Ok(())
    }

    async fn run_demand_operation(&self, job_id: &str, start: bool) -> Result<()> {
        let mut job = self.store.job(job_id)?;
        let before = self.retention(job_id);
        let changed: Result<()> = async {
            self.close_surface(job_id).await?;
            if start {
                self.restore_demand_runtime(&mut job).await?;
                succeed(&mut job, JobStatus::Complete);
            } else {
                self.engine.pause(&job).await?;
                self.keep_retained_unit(&mut job)?;
                succeed(&mut job, JobStatus::Stopped);
                job.gateway_slot = None;
            }
            Ok(())
        }
        .await;
        if let Err(error) = changed {
            let operation = if start {
                FailedOperation::Start
            } else {
                FailedOperation::Stop
            };
            self.record_failure(&mut job, &error, before, operation)?;
            if job.unit.is_none() {
                job.gateway_slot = None;
            }
        }
        job.operation = None;
        self.store.put_job(&job)
    }
}

fn no_demand_environment() -> Fault {
    refuse(
        404,
        "This team has no on-demand local environment for that problem.",
    )
}

/// Runtime changes shared by every path, and how their failures are recorded.
impl HostingDomain {
    fn retention(&self, job_id: &str) -> u64 {
        self.retentions.borrow().get(job_id).copied().unwrap_or(0)
    }

    async fn close_surface(&self, job_id: &str) -> Result<()> {
        match self.surfaces() {
            Some(surfaces) => surfaces.close(job_id).await,
            None => Ok(()),
        }
    }

    /// Removes the job's runtime, if it owns one, and then its ownership record.
    async fn discard_runtime(&self, job: &mut Job) -> Result<()> {
        if job.unit.is_some() {
            self.remove_runtime(job).await?;
            job.unit = None;
            job.removing_since = None;
            self.store.put_job(job)?;
        }
        Ok(())
    }

    /// However many processes take part, one after the other, their time counts together.
    async fn remove_runtime(&self, job: &mut Job) -> Result<()> {
        if job.removing_since.is_none() {
            job.removing_since = Some(self.now());
            self.store.put_job(job)?;
        }
        self.engine.stop(job).await
    }

    /// Starts the job's runtime, storing its descriptor before the runtime can exist.
    async fn start_runtime(&self, job: &mut Job) -> Result<()> {
        let requested = job.clone();
        let owner = RefCell::new(&mut *job);
        let mut retain = |unit: Option<String>| {
            let mut job = owner.borrow_mut();
            job.unit = unit;
            self.store.put_job(&job)
        };
        self.engine.start(&requested, &mut retain).await
    }

    /// An engine may have stored a newer descriptor while it worked, such as the routes of a
    /// publication. What `job` was read with must not replace it.
    /// What another host with the same rows would do as well, or nobody any more without them.
    pub fn unfinished(&self) -> Result<Unfinished> {
        let events = self.store.events()?.into_iter();
        let events = events
            .filter(|event| matches!(event.status, EventStatus::Deploying | EventStatus::Ready));
        let mut environments = 0;
        for job in self.store.all_jobs()? {
            environments += usize::from(job.unit.is_some() && !job.is_native()?);
        }
        Ok(Unfinished {
            events: events.map(|event| event.name).collect(),
            environments,
        })
    }

    fn keep_retained_unit(&self, job: &mut Job) -> Result<()> {
        job.unit = self.store.job(&job.job_id)?.unit;
        Ok(())
    }

    /// A network adapter may have stopped the runtime itself and kept it; that is not a loss.
    fn record_failure(
        &self,
        job: &mut Job,
        error: &Fault,
        before: u64,
        operation: FailedOperation,
    ) -> Result<()> {
        job.diagnostic = None;
        job.removing_since = None;
        let retained = self.store.job(&job.job_id)?;
        job.unit = retained.unit;
        if job.network_isolation_version == Some(1)
            && retained.status == JobStatus::Stopped
            && job.unit.is_some()
            && self.retention(&job.job_id) != before
        {
            job.status = JobStatus::Stopped;
            job.error = retained.error;
            job.gateway_slot = None;
            return Ok(());
        }
        job.status = JobStatus::Failed;
        job.error = Some(truncate(&error.to_string(), 2000));
        job.diagnostic = Some(Diagnostic {
            reference: identifier(&*self.platform, self.now()),
            operation,
            problem_id: job.problem_id.clone(),
        });
        Ok(())
    }

    /// Whether one of the event's environments is being changed on its own.
    fn event_busy(&self, event_id: &str) -> Result<bool> {
        let running = self
            .busy_jobs
            .borrow()
            .values()
            .any(|busy| busy == event_id);
        let accepted = |job: &Job| job.operation.is_some();
        Ok(running || (self.shared() && self.store.event_jobs(event_id)?.iter().any(accepted)))
    }

    /// Whether work on this environment was accepted and has not ended.
    pub(crate) fn changing(&self, job: &Job) -> bool {
        self.busy_jobs.borrow().contains_key(&job.job_id) || (self.shared() && job.unfinished())
    }

    /// What is being done to all environments of an event.
    pub(crate) fn event_work(&self, event_id: &str) -> Result<Option<EventWork>> {
        if !self.shared() {
            return Ok(self.busy_events.borrow().get(event_id).copied());
        }
        let jobs = self.store.event_jobs(event_id)?;
        let mut own = jobs.iter().filter(|job| job.operation.is_none());
        Ok(own.find_map(|job| match job.status {
            JobStatus::Pending | JobStatus::InProgress => Some(EventWork::Prepare),
            JobStatus::Deleting => Some(EventWork::Delete),
            _ => None,
        }))
    }

    /// Refuses while something is done to all environments of an event.
    pub(crate) fn assert_idle(&self, event_id: &str) -> Result<()> {
        let state = match self.event_work(event_id)? {
            None => return Ok(()),
            Some(EventWork::Prepare) => "prepared",
            Some(EventWork::Delete) => "deleted",
        };
        bail!(
            409,
            "An environment operation is already in progress: the event's environments are being {state}. Retry this action once it finishes."
        );
    }

    /// Runs accepted work on every environment of an event. On a shared service the stored state
    /// is what was accepted, and [`HostingDomain::reconcile`] does it.
    fn launch<F: Future<Output = Result<()>> + 'static>(
        &self,
        event_id: &str,
        kind: EventWork,
        work: impl FnOnce(Rc<Self>) -> F + 'static,
    ) {
        if self.shared() {
            return;
        }
        self.busy_events
            .borrow_mut()
            .insert(event_id.to_owned(), kind);
        let id = event_id.to_owned();
        self.track(event_id, |host| async move {
            let result = work(Rc::clone(&host)).await;
            host.busy_events.borrow_mut().remove(&id);
            result
        });
    }
}

/// Preparing an event.
impl HostingDomain {
    /// Append only stopped, on-demand jobs. Existing jobs, including retained state,
    /// are never fed back into the planner or rewritten.
    pub(crate) async fn add_external_problems(
        &self,
        event: &HostedEvent,
        body: &Map<String, Value>,
        token: &str,
    ) -> Result<ApiResponse> {
        let teams = self.store.teams(&event.event_id)?;
        let additions = self.external_additions(event, body, teams.len())?;
        let mut plan = HostedEvent {
            problems: additions,
            ..event.clone()
        };
        self.serial(SLOT_QUEUE, async {
            let jobs = self.plan_deployment(&mut plan, &teams, &[], false).await?;
            if jobs.iter().any(|job| job.status != JobStatus::Stopped)
                || plan.network_isolation_version != event.network_isolation_version
            {
                bail!(
                    409,
                    "These exercises require a new event with different environment settings."
                );
            }
            self.store.transaction(|| {
                self.store
                    .authenticate_admin(token, self.now())?
                    .require(OrganizerPermission::RunEvents)?;
                self.assert_idle(&event.event_id)?;
                let mut current = self.current_event(&event.event_id)?;
                if current != *event || self.event_busy(&event.event_id)? {
                    bail!(409, "Wait for changes to finish and reload this event.");
                }
                current.problems.extend(plan.problems);
                for job in &jobs {
                    self.store.put_job(job)?;
                }
                self.save_event(&mut current)?;
                Ok(ApiResponse::ok(
                    json!({"problemCount":current.problems.len()}),
                ))
            })
        })
        .await
    }

    pub(crate) async fn deploy_event(
        &self,
        event: &mut HostedEvent,
        body: &Map<String, Value>,
        // None for what an organizer scheduled.
        token: Option<&str>,
    ) -> Result<ApiResponse> {
        let redeployable = crate::rules::hosting::deploying(event)?;
        if self.event_busy(&event.event_id)? {
            bail!(409, "A team environment operation is still in progress.");
        }
        let failed_only = match body.get("retryFailedOnly") {
            None => false,
            Some(Value::Bool(true)) => true,
            Some(_) => return Err(unsupported_deployment()),
        };
        if body.keys().any(|key| key != "retryFailedOnly") {
            return Err(unsupported_deployment());
        }
        let teams = self.store.teams(&event.event_id)?;
        assert_roster(&event.problems, teams.len())?;
        let existing = self.store.event_jobs(&event.event_id)?;
        let mut gateways = 0;
        for problem in &event.problems {
            let eager = !on_demand_container(event, &problem.definition)?;
            gateways += usize::from(eager && self.engine.requires_gateway(&problem.definition)?);
        }
        self.assert_gateway_capacity(teams.len() * gateways)?;
        // Slot allocation reads every event's jobs, so serialize it across events too.
        let targets = self
            .serial(SLOT_QUEUE, async {
                let planned = self
                    .plan_deployment(event, &teams, &existing, failed_only)
                    .await?;
                self.store.transaction(|| {
                    if let Some(token) = token {
                        let principal = self.store.authenticate_admin(token, self.now())?;
                        principal.require(OrganizerPermission::RunEvents)?;
                    }
                    // An end time already in the past would end the re-prepared event the moment
                    // it started.
                    if redeployable && event.ends().is_some_and(|ends| ends <= self.now()) {
                        event.ends_at = None;
                    }
                    let removal = event.teardown_at.as_deref().and_then(parse_date);
                    if redeployable && removal.is_some_and(|removal| removal <= self.now()) {
                        event.teardown_at = None;
                        event.schedule_error = None;
                    }
                    event.status = EventStatus::Deploying;
                    self.save_event(event)?;
                    planned.iter().try_for_each(|job| self.store.put_job(job))
                })?;
                Ok::<_, Fault>(planned)
            })
            .await?;
        let replaced = targets
            .iter()
            .filter(|job| existing.iter().any(|prior| prior.job_id == job.job_id))
            .count();
        let answer = json!({
            "eventId": event.event_id,
            "enqueued": targets.len(),
            "skipped": existing.len() - replaced,
        });
        let event = event.clone();
        self.launch(
            &event.event_id.clone(),
            EventWork::Prepare,
            move |host| async move {
                host.start_jobs(&event, &targets).await?;
                let mut latest = host.store.event(&event.event_id)?;
                let mut ready = true;
                for job in host.store.event_jobs(&event.event_id)? {
                    ready &= job.status == JobStatus::Complete
                        || (job.status == JobStatus::Stopped
                            && on_demand_container(&event, &job.definition)?);
                }
                if ready {
                    latest.status = EventStatus::Ready;
                }
                host.save_event(&mut latest)
            },
        );
        Ok(ApiResponse::new(202, answer))
    }

    async fn plan_deployment(
        &self,
        event: &mut HostedEvent,
        teams: &[Team],
        existing: &[Job],
        failed_only: bool,
    ) -> Result<Vec<Job>> {
        for problem in &event.problems {
            if self.engine.network_requirement(&problem.definition)? == Some(1) {
                event.network_isolation_version = Some(1);
                break;
            }
        }
        let event = &*event;
        let mut occupied = self.recorded_offsets(None)?;
        let mut planned = Vec::new();
        for team in teams {
            for problem in &event.problems {
                let previous = existing.iter().find(|job| {
                    job.team_id == team.team_id && job.problem_id == problem.problem_id
                });
                if !deploys(previous, failed_only) {
                    continue;
                }
                let mut job = match previous {
                    Some(job) => job.clone(),
                    None => self.new_job(event, team, problem, &mut occupied).await?,
                };
                if event.network_isolation_version == Some(1)
                    && definition_kind(&problem.definition)? == DefinitionKind::Compose
                {
                    job.network_isolation_version = Some(1);
                }
                planned.push(job);
            }
        }
        let mut demand = Vec::new();
        for job in &mut planned {
            if job.unit.is_none() && on_demand_container(event, &job.definition)? {
                demand.push(job);
            }
        }
        self.allocate_demand_ports(&mut demand).await?;
        if self.shared() {
            for job in &mut planned {
                job.status = JobStatus::Pending;
            }
        }
        Ok(planned)
    }

    async fn new_job(
        &self,
        event: &HostedEvent,
        team: &Team,
        problem: &Problem,
        occupied: &mut HashSet<i64>,
    ) -> Result<Job> {
        let demand = on_demand_container(event, &problem.definition)?;
        let offset = if demand {
            0
        } else {
            self.free_slot(&problem.definition, occupied).await?
        };
        Ok(Job {
            network_isolation_version: None,
            job_id: identifier(&*self.platform, self.now()),
            event_id: event.event_id.clone(),
            team_id: team.team_id.clone(),
            problem_id: problem.problem_id.clone(),
            definition: problem.definition.clone(),
            offset,
            runtime_ports: None,
            gateway_slot: None,
            status: if demand {
                JobStatus::Stopped
            } else {
                JobStatus::Pending
            },
            unit: None,
            error: None,
            diagnostic: None,
            deployed_at: None,
            operation: None,
            removing_since: None,
            resume_after_local_down: false,
            extra: Map::new(),
        })
    }

    /// Whether another process began to build this environment's runtime. What is retained then
    /// belongs to that build; an environment still waiting for one retains its previous runtime.
    fn building(&self, job: &Job) -> bool {
        self.shared() && job.status == JobStatus::InProgress && job.deployed_at.is_none()
    }

    /// Stacks are made at the same time. Containers take this computer one after the other.
    async fn start_jobs(&self, event: &HostedEvent, jobs: &[Job]) -> Result<()> {
        let (mut stacks, mut others) = (Vec::new(), Vec::new());
        for job in jobs {
            if definition_kind(&job.definition)? == DefinitionKind::Cloudformation {
                stacks.push(&*job.job_id);
            } else if !on_demand_container(event, &job.definition)? {
                others.push(&*job.job_id);
            }
        }
        let stacks = futures_util::stream::iter(stacks)
            .map(|id| self.start_job(id))
            .buffer_unordered(MAX_STACKS)
            .collect::<Vec<_>>();
        let others = async {
            for id in others {
                self.start_job(id).await?;
            }
            Ok(())
        };
        let (stacks, others) = futures_util::future::join(stacks, others).await;
        stacks.into_iter().chain([others]).collect()
    }

    /// Rebuilds one environment; its failure is recorded on the job, never returned.
    async fn start_job(&self, job_id: &str) -> Result<()> {
        let mut job = self.store.job(job_id)?;
        let before = self.retention(job_id);
        let started: Result<()> = async {
            if !self.building(&job) {
                // Always: a gateway opened for this job's previous runtime must not outlive it,
                // even when the runtime itself is already gone.
                self.close_surface(job_id).await?;
                self.discard_runtime(&mut job).await?;
                self.keep_or_move_slot(&mut job).await?;
                job.deployed_at = None;
                succeed(&mut job, JobStatus::InProgress);
                self.store.put_job(&job)?;
            }
            self.start_runtime(&mut job).await?;
            job.status = JobStatus::Complete;
            job.deployed_at = Some(self.now());
            Ok(())
        }
        .await;
        if let Err(error) = started {
            self.record_failure(&mut job, &error, before, FailedOperation::Start)?;
        }
        self.store.put_job(&job)
    }

    /// A retry keeps its block unless something else took the ports in the meantime, or a removed
    /// environment's block was recorded for another environment since.
    async fn keep_or_move_slot(&self, job: &mut Job) -> Result<()> {
        if !self.engine.requires_gateway(&job.definition)? {
            return Ok(());
        }
        let slot = job.offset / SLOT_STRIDE;
        // The host may have restarted with a narrower --gateway-ports range than this slot needs.
        let in_range = job.offset % SLOT_STRIDE == 0 && (1..=self.slots()).contains(&slot);
        let mut others = self.recorded_offsets(Some(&job.job_id))?;
        if !in_range
            || others.contains(&job.offset)
            || !self.slot_free(&job.definition, job.offset).await?
        {
            job.offset = self
                .serial(SLOT_QUEUE, async {
                    others = self.recorded_offsets(Some(&job.job_id))?;
                    self.free_slot(&job.definition, &mut others).await
                })
                .await?;
        }
        Ok(())
    }
}

fn unsupported_deployment() -> Fault {
    refuse(
        422,
        "Only full deployment or failed-environment retry is supported locally.",
    )
}

/// Removing an event's environments, and operations on one environment.
impl HostingDomain {
    pub(crate) fn teardown_event(&self, event: &mut HostedEvent) -> Result<ApiResponse> {
        crate::rules::hosting::removing(event.status)?;
        let mut jobs = self.store.event_jobs(&event.event_id)?;
        let total = jobs.len();
        jobs.retain(|job| job.status != JobStatus::Deleted);
        crate::rules::hosting::retry_removal(event.status, jobs.is_empty())?;
        if self.event_busy(&event.event_id)? {
            bail!(409, "A team environment operation is still in progress.");
        }
        self.store.transaction(|| {
            self.tick_match(event, true)?;
            event.status = EventStatus::Teardown;
            // Play stops here even when it was scheduled to go on, so nothing later is a gap.
            if event.starts_at.is_some() && event.ends().is_none_or(|ends| ends > self.now()) {
                event.ends_at = Some(iso(self.now()));
            }
            self.save_event(event)?;
            for job in &mut jobs {
                job.status = JobStatus::Deleting;
                self.store.put_job(job)?;
            }
            Ok(())
        })?;
        let answer = json!({
            "eventId": event.event_id,
            "enqueued": jobs.len(),
            "skipped": total - jobs.len(),
        });
        self.launch(&event.event_id, EventWork::Delete, move |host| async move {
            for job in jobs {
                host.remove_job(job).await?;
            }
            Ok(())
        });
        Ok(ApiResponse::new(202, answer))
    }

    async fn remove_job(&self, mut job: Job) -> Result<()> {
        let before = self.retention(&job.job_id);
        if let Err(error) = self.remove_environment(&mut job).await {
            self.record_failure(&mut job, &error, before, FailedOperation::Teardown)?;
        }
        self.store.put_job(&job)
    }

    /// Does what was accepted for one environment, wherever an earlier process left it.
    pub(crate) async fn continue_job(&self, job_id: &str) -> Result<()> {
        let job = self.store.job(job_id)?;
        match (job.operation, job.status) {
            (Some(operation), _) => self.run_job_operation(job_id, operation).await,
            (None, JobStatus::Pending | JobStatus::InProgress) => {
                self.start_job(job_id).await?;
                self.promote_if_deployed(&job.event_id)
            }
            (None, JobStatus::Deleting) => self.remove_job(job).await,
            _ => Ok(()),
        }
    }

    async fn remove_environment(&self, job: &mut Job) -> Result<()> {
        self.close_surface(&job.job_id).await?;
        if job.unit.is_some() {
            self.remove_runtime(job).await?;
        }
        job.unit = None;
        succeed(job, JobStatus::Deleted);
        Ok(())
    }

    /// Stop, restart or tear down exactly one team/problem environment of this event.
    pub(crate) async fn operate_job(
        &self,
        event: &HostedEvent,
        job_id: &str,
        operation: JobOperation,
        token: &str,
    ) -> Result<ApiResponse> {
        let unknown = || refuse(404, "Deployment not found in this event.");
        if !valid_identifier(job_id) {
            return Err(unknown());
        }
        let mut job = self.store.job(job_id)?;
        // The job identifier is not a capability: it must belong to the event in the path.
        if job.event_id != event.event_id {
            return Err(unknown());
        }
        if self.changing(&job) || job.operation.is_some() {
            bail!(
                409,
                "An operation on this environment is already in progress."
            );
        }
        assert_job_operation(event, &job, operation)?;
        if job.runtime_ports.is_some() && operation != JobOperation::Teardown {
            let start = operation == JobOperation::Restart;
            return self
                .serial(SLOT_QUEUE, async {
                    if start {
                        self.prepare_demand_start(&mut job).await?;
                    }
                    let principal = self.store.authenticate_admin(token, self.now())?;
                    principal.require(OrganizerPermission::RunEvents)?;
                    self.accept_demand(job, start)
                })
                .await;
        }
        job.operation = Some(operation);
        self.store.transaction(|| self.store.put_job(&job))?;
        let id = job.job_id.clone();
        self.work_on(&job, move |host| async move {
            host.run_job_operation(&id, operation).await
        });
        Ok(ApiResponse::new(
            202,
            json!({ "eventId": event.event_id, "jobId": job_id, "operation": operation }),
        ))
    }

    async fn run_job_operation(&self, job_id: &str, operation: JobOperation) -> Result<()> {
        let mut job = self.store.job(job_id)?;
        if operation == JobOperation::Restart
            && (matches!(job.status, JobStatus::Failed | JobStatus::Deleted) || self.building(&job))
        {
            // A missing or failed environment is rebuilt exactly like a deployment retry. The
            // operation marker stays until the rebuild has finished.
            self.start_job(job_id).await?;
            job = self.store.job(job_id)?;
        } else {
            // Persist a non-linkable state before the gateway is closed, so no portal poll can
            // reopen it while the environment changes (the marker is already stored).
            match operation {
                JobOperation::Restart => job.status = JobStatus::InProgress,
                JobOperation::Teardown => job.status = JobStatus::Deleting,
                JobOperation::Stop => {}
            }
            self.store.put_job(&job)?;
            let before = self.retention(job_id);
            if let Err(error) = self.change_environment(&mut job, operation).await {
                self.record_failure(&mut job, &error, before, operation.into())?;
            }
        }
        job.operation = None;
        self.store.put_job(&job)?;
        self.promote_if_deployed(&job.event_id)
    }

    /// Stops, resumes or removes the runtime in place; `job` records the resulting state.
    async fn change_environment(&self, job: &mut Job, operation: JobOperation) -> Result<()> {
        match operation {
            JobOperation::Stop => {
                self.close_surface(&job.job_id).await?;
                self.engine.pause(job).await?;
                self.keep_retained_unit(job)?;
                succeed(job, JobStatus::Stopped);
                if job.runtime_ports.is_some() {
                    job.gateway_slot = None;
                }
            }
            JobOperation::Restart => {
                self.close_surface(&job.job_id).await?;
                self.engine.resume(job).await?;
                self.keep_retained_unit(job)?;
                succeed(job, JobStatus::Complete);
            }
            JobOperation::Teardown => self.remove_environment(job).await?,
        }
        Ok(())
    }

    /// A deploying event becomes ready once every one of its environments is running.
    pub(crate) fn promote_if_deployed(&self, event_id: &str) -> Result<()> {
        let mut event = self.store.event(event_id)?;
        let complete = |job: &Job| job.status == JobStatus::Complete;
        if event.status == EventStatus::Deploying
            && self.store.event_jobs(event_id)?.iter().all(complete)
        {
            event.status = EventStatus::Ready;
            self.save_event(&mut event)?;
        }
        Ok(())
    }
}

/// Host start and stop.
impl HostingDomain {
    /// Only the private local launcher calls this, after listeners and accepted work drain.
    pub async fn stop_local_environments(&self) -> Result<LocalStop> {
        let jobs = self.store.all_jobs()?;
        let mut result = LocalStop::default();
        let mut running = Vec::new();
        let mut applications = Vec::new();
        self.store.transaction(|| {
            for mut job in jobs {
                let kind = job.kind()?;
                if job.unit.is_none() {
                    continue;
                }
                if kind == DefinitionKind::Application {
                    applications.push(job.job_id);
                    continue;
                }
                if matches!(kind, DefinitionKind::Cloudformation | DefinitionKind::Cloud) {
                    result.cloud += 1;
                }
                if kind != DefinitionKind::Compose || job.status != JobStatus::Complete {
                    continue;
                }
                let event = self.store.event(&job.event_id)?;
                let over = crate::model::scoring_ended(&event);
                job.resume_after_local_down =
                    !over && !on_demand_container(&event, &job.definition)?;
                job.operation = Some(JobOperation::Stop);
                self.store.put_job(&job)?;
                running.push(job.job_id);
            }
            Ok(())
        })?;
        // Every container has ten seconds to end by itself, so one after another takes minutes.
        let stops = running.iter();
        let stops = stops.map(|job_id| self.run_job_operation(job_id, JobOperation::Stop));
        let stops = futures_util::stream::iter(stops).buffer_unordered(8);
        let stops: Vec<Result<()>> = stops.collect().await;
        stops.into_iter().collect::<Result<()>>()?;
        // An application of this machine keeps no state between two starts, so it is removed.
        for job_id in &applications {
            self.run_job_operation(job_id, JobOperation::Teardown)
                .await?;
        }
        running.extend(applications);
        for job in self.store.all_jobs()? {
            let stopped = matches!(job.status, JobStatus::Stopped | JobStatus::Deleted);
            result.stopped += usize::from(stopped && running.contains(&job.job_id));
            let local = matches!(
                job.kind()?,
                DefinitionKind::Compose | DefinitionKind::Application
            );
            if job.unit.is_some() && !stopped && local {
                result.failed.push(job);
            }
        }
        Ok(result)
    }

    /// Re-adopts recorded runtimes before the listeners open. Jobs recover concurrently: an
    /// outage affecting every environment costs one readiness timeout, not one per job.
    pub async fn recover(&self) -> Result<()> {
        self.validate_runtime_reservations()?;
        self.store.transaction(|| self.capture_all_events())?;
        self.recover_disruptions()?;
        // A forced archive keeps the failed operation and the original
        // ownership evidence. Re-adoption would overwrite them on startup.
        let archived: HashSet<_> = self
            .store
            .events()?
            .into_iter()
            .filter(|event| event.status == EventStatus::Archived)
            .map(|event| event.event_id)
            .collect();
        let jobs = self.store.all_jobs()?;
        let recovered = jobs
            .into_iter()
            .filter(|job| !archived.contains(&job.event_id))
            .map(|job| self.recover_job(job));
        futures_util::future::join_all(recovered)
            .await
            .into_iter()
            .collect::<Result<()>>()?;
        for mut event in self.store.events()? {
            if !matches!(event.status, EventStatus::Deploying | EventStatus::Ready) {
                continue;
            }
            let ready = event.status == EventStatus::Ready;
            let jobs = self.store.event_jobs(&event.event_id)?;
            let expected = event.problems.len() * self.store.teams(&event.event_id)?.len();
            // A ready event keeps running when the organizer deliberately stopped or removed one
            // team's environment; only a lost environment makes it deployable again.
            let recovered = jobs.len() == expected
                && jobs.iter().all(|job| {
                    job.status == JobStatus::Complete
                        || (ready && matches!(job.status, JobStatus::Stopped | JobStatus::Deleted))
                });
            // An event with a start time stays ready: one lost environment is repaired by its own
            // restart instead of closing the scoring gate for every team.
            event.status = if recovered || (ready && event.starts_at.is_some()) {
                EventStatus::Ready
            } else {
                EventStatus::Deploying
            };
            self.save_event(&mut event)?;
        }
        Ok(())
    }

    async fn recover_job(&self, mut job: Job) -> Result<()> {
        let kind = job.kind()?;
        if job.resume_after_local_down && job.unit.is_some() && kind == DefinitionKind::Compose {
            return self.resume_after_down(job).await;
        }
        // Resume the accepted intent before adopting an environment that may be unchanged.
        if let Some(operation) = job.operation {
            if job.runtime_ports.is_some() && operation != JobOperation::Teardown {
                let start = operation == JobOperation::Restart;
                return self.run_demand_operation(&job.job_id, start).await;
            }
            // Older hosts accepted this operation before discovering that the runtime cannot
            // pause. Re-adopt the retained environment and fail only the accepted intent.
            if operation != JobOperation::Stop || kind.pausable() {
                return self.run_job_operation(&job.job_id, operation).await;
            }
        } else {
            // A stopped environment keeps its containers and ownership until it is restarted.
            if job.status == JobStatus::Deleted
                || (job.status == JobStatus::Stopped && job.unit.is_some())
            {
                return Ok(());
            }
            if job.unit.is_none() {
                return self.recover_unowned(job);
            }
        }
        let before = self.retention(&job.job_id);
        let removing = job.status == JobStatus::Deleting && job.operation.is_none();
        let recovered = if removing {
            self.remove_runtime(&mut job).await
        } else {
            self.engine.recover(&job).await
        };
        match recovered {
            Ok(()) if removing => {
                job.unit = None;
                succeed(&mut job, JobStatus::Deleted);
            }
            Ok(()) => {
                self.keep_retained_unit(&mut job)?;
                succeed(&mut job, JobStatus::Complete);
            }
            Err(error) => {
                let operation = job.operation.map_or(FailedOperation::Recover, Into::into);
                self.record_failure(&mut job, &error, before, operation)?;
            }
        }
        job.operation = None;
        self.store.put_job(&job)
    }

    /// Resumes directly even after a failed stop: rebuilding would remove the old runtime first,
    /// which must never happen during state-preserving recovery.
    async fn resume_after_down(&self, mut job: Job) -> Result<()> {
        job.operation = Some(JobOperation::Restart);
        job.status = JobStatus::InProgress;
        self.store.put_job(&job)?;
        let before = self.retention(&job.job_id);
        match self.engine.resume(&job).await {
            Ok(()) => {
                self.keep_retained_unit(&mut job)?;
                succeed(&mut job, JobStatus::Complete);
                job.resume_after_local_down = false;
            }
            Err(error) => {
                self.record_failure(&mut job, &error, before, FailedOperation::Restart)?;
            }
        }
        job.operation = None;
        self.store.put_job(&job)
    }

    fn recover_unowned(&self, mut job: Job) -> Result<()> {
        match job.status {
            JobStatus::Deleting => succeed(&mut job, JobStatus::Deleted),
            JobStatus::Pending | JobStatus::InProgress => {
                let lost = Fault::internal(
                    "Startup was interrupted before runtime ownership was acquired. Retry deployment.",
                );
                let before = self.retention(&job.job_id);
                self.record_failure(&mut job, &lost, before, FailedOperation::Recover)?;
            }
            _ => return Ok(()),
        }
        self.store.put_job(&job)
    }
}
