//! The runtime engine of container exercises: one Compose project per team and problem, on its
//! own ports, networks and files, and behind the network guard where the event requires it.

mod halts;
mod latch;
mod lifecycle;
mod plans;
mod publications;
mod relays;
mod seams;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::{LocalBoxFuture, Shared};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use tenkacloud_core::engine::{
    AssertCurrent, ContainerCost, GatewayPolicy, NetworkState, PublishedServiceId, PublishedTarget,
    Retain, RuntimeEngine, TerminalHandlers, TerminalProcess, WorkbenchAction,
};
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::model::{
    Context, DefinitionKind, EngineResult, Job, JobStatus, Problem, RuntimePorts, definition_kind,
};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{bail, fail};
use tenkacloud_network::{
    NetworkGuard, NetworkPlan, VpnAdmission, VpnIngress, is_vpn_policy_revoked,
};
use url::Url;

use crate::budget::bounded_compose;
use crate::compose::DockerCli;
use crate::definition::{DockerDefinition, pinned_problem};
use crate::loopback::{loopback_url, origin};
use crate::play::Play;
use crate::ports::{published_ports, remap_compose};
use crate::problem::{ContainerProblem, Scoring};
use crate::relay::LoopbackRelays;
use crate::unit::ComposeUnit;
use crate::verify::{Submission, Verdict, verify};
use crate::workbench;
use halts::{Halt, Unconfirmed};
use latch::Latches;
use publications::SharedServices;
use seams::{Containers, Guard, Ingress};

const NOT_RECOVERED: &str = "Problem environment has not been recovered.";

/// How this host runs container exercises.
pub struct DockerHosting {
    pub problems: Vec<Problem>,
    /// The host's private data directory.
    pub data: PathBuf,
    /// `--docker-network-pool`, already validated.
    pub network_pool: Option<String>,
    /// `--competition-network`: every environment runs behind the network guard.
    pub competition_network: bool,
    /// Runs the problems that are judged and scored here but have no containers.
    pub uncontained: Option<Rc<dyn Uncontained>>,
}

/// Environments that are judged and scored like container exercises, but run without containers.
#[async_trait(?Send)]
pub trait Uncontained {
    /// What a team sees of its environment, by label; `None` while it does not run.
    fn access(&self, job: &Job) -> Option<IndexMap<String, String>>;
    async fn verify(&self, job: &Job, answer: &str, check: Option<&str>) -> Result<Verdict>;
}

/// The container exercises of this host.
#[derive(Clone)]
pub struct DockerHostingEngine(Rc<Engine>);

/// An environment this process has admitted: its unit, and its problem on its assigned ports.
struct Started {
    unit: ComposeUnit,
    problem: ContainerProblem,
}

/// The last successful audit of an admitted environment.
struct Proof {
    started: Rc<Started>,
    plan: NetworkPlan,
    verified_at: i64,
    attempted_at: i64,
}

type GatewayPort = dyn Fn(&Job) -> Result<u16>;

struct Vpn {
    ingress: Rc<dyn Ingress>,
    gateway_port: Option<Box<GatewayPort>>,
}

struct Engine {
    problems: Rc<Vec<Problem>>,
    data: PathBuf,
    network_pool: Option<String>,
    competition_network: bool,
    uncontained: Option<Rc<dyn Uncontained>>,
    platform: Rc<dyn Platform>,
    containers: Rc<dyn Containers>,
    guard: Rc<dyn Guard>,
    isolation_mandatory: Cell<bool>,
    unisolated_lan: Cell<bool>,
    ledger: RefCell<Option<Rc<dyn NetworkState>>>,
    vpn: RefCell<Option<Rc<Vpn>>>,
    vpn_seal_failure: RefCell<Option<Fault>>,
    running: RefCell<HashMap<String, Rc<Started>>>,
    proofs: RefCell<HashMap<String, Proof>>,
    /// Subnets of environments that Docker may not show yet.
    reservations: RefCell<HashMap<String, Vec<String>>>,
    relays: RefCell<HashMap<String, (u64, Rc<LoopbackRelays>)>>,
    relay_closures: RefCell<HashMap<String, Shared<LocalBoxFuture<'static, ()>>>>,
    /// Starts and recoveries that have not admitted their environment yet.
    admissions: Rc<Latches>,
    /// Changes of an event's network policy, one after the other across all events.
    policy_changes: Rc<Latches>,
    last_policy_change: RefCell<Option<latch::Opened>>,
    /// Counts the policy changes of each event.
    epochs: RefCell<HashMap<String, u64>>,
    /// The event whose rules are being replaced right now.
    applying: RefCell<Option<String>>,
    public_views: RefCell<HashMap<String, (String, SharedServices)>>,
    audits: RefCell<HashMap<String, Shared<LocalBoxFuture<'static, ()>>>>,
    halts: RefCell<HashMap<String, (u64, Halt)>>,
    unconfirmed: RefCell<HashMap<String, Unconfirmed>>,
    identifiers: Cell<u64>,
}

fn missing() -> Fault {
    Fault::internal("Required competition runtime state is missing.")
}

impl DockerHostingEngine {
    pub fn new(
        hosting: DockerHosting,
        docker: DockerCli,
        guard: Rc<NetworkGuard>,
        platform: Rc<dyn Platform>,
    ) -> Self {
        Self::with(hosting, Rc::new(docker), guard, platform)
    }

    fn with(
        hosting: DockerHosting,
        containers: Rc<dyn Containers>,
        guard: Rc<dyn Guard>,
        platform: Rc<dyn Platform>,
    ) -> Self {
        Self(Rc::new(Engine {
            problems: Rc::new(hosting.problems),
            data: hosting.data,
            network_pool: hosting.network_pool,
            competition_network: hosting.competition_network,
            uncontained: hosting.uncontained,
            platform,
            containers,
            guard,
            isolation_mandatory: Cell::default(),
            unisolated_lan: Cell::default(),
            ledger: RefCell::default(),
            vpn: RefCell::default(),
            vpn_seal_failure: RefCell::default(),
            running: RefCell::default(),
            proofs: RefCell::default(),
            reservations: RefCell::default(),
            relays: RefCell::default(),
            relay_closures: RefCell::default(),
            admissions: Rc::default(),
            policy_changes: Rc::default(),
            last_policy_change: RefCell::default(),
            epochs: RefCell::default(),
            applying: RefCell::default(),
            public_views: RefCell::default(),
            audits: RefCell::default(),
            halts: RefCell::default(),
            unconfirmed: RefCell::default(),
            identifiers: Cell::default(),
        }))
    }

    /// What a listener that others can reach demands, before anything is recovered. It is never
    /// lifted again.
    pub fn require_network_isolation(&self) -> Result<()> {
        let engine = &self.0;
        if engine.unisolated_lan.get() {
            fail!("Network isolation cannot be required after unisolated Docker LAN hosting.");
        }
        engine.isolation_mandatory.set(true);
        engine.assert_retained_isolation(&engine.jobs()?)
    }

    /// `--unsafe-docker-lan`: a trusted group shares one LAN, so new environments run without the
    /// guard. Authentication and data stay separate.
    pub fn allow_unisolated_docker_lan(&self) -> Result<()> {
        let engine = &self.0;
        if engine.competition_network {
            fail!("Unisolated Docker LAN hosting cannot be combined with --competition-network.");
        }
        engine.isolation_mandatory.set(false);
        engine.unisolated_lan.set(true);
        Ok(())
    }

    /// From here on the ingress admits exactly the environments whose isolation is proven.
    /// `gateway_port` names the host port of an environment's Web gateway.
    pub fn bind_vpn_ingress(
        &self,
        ingress: VpnIngress,
        gateway_port: Option<Box<GatewayPort>>,
    ) -> Result<()> {
        self.0.bind_ingress(Rc::new(ingress), gateway_port)
    }
}

impl Engine {
    fn next_id(&self) -> u64 {
        self.identifiers.set(self.identifiers.get() + 1);
        self.identifiers.get()
    }

    fn ledger(&self) -> Option<Rc<dyn NetworkState>> {
        self.ledger.borrow().clone()
    }

    /// Every job of the host ledger; none before it is bound.
    fn jobs(&self) -> Result<Vec<Job>> {
        self.ledger()
            .map_or_else(|| Ok(Vec::new()), |ledger| ledger.jobs())
    }

    fn running(&self, job_id: &str) -> Option<Rc<Started>> {
        self.running.borrow().get(job_id).cloned()
    }

    fn is_current(&self, job_id: &str, started: &Rc<Started>) -> bool {
        let running = self.running.borrow();
        running
            .get(job_id)
            .is_some_and(|current| Rc::ptr_eq(current, started))
    }

    fn epoch(&self, event_id: &str) -> u64 {
        self.epochs.borrow().get(event_id).copied().unwrap_or(0)
    }

    fn applying(&self, event_id: &str) -> bool {
        self.applying.borrow().as_deref() == Some(event_id)
    }

    /// One failure that stands for several. Their causes go to the host terminal: only the
    /// message is stored and shown.
    fn aggregate(&self, message: &str, causes: &[Fault]) -> Fault {
        let causes: Vec<String> = causes.iter().map(ToString::to_string).collect();
        self.platform
            .log(&format!("{message} ({})", causes.join("; ")));
        Fault::internal(message)
    }

    fn bind_ingress(
        &self,
        ingress: Rc<dyn Ingress>,
        gateway_port: Option<Box<GatewayPort>>,
    ) -> Result<()> {
        if !self.competition_network || self.vpn.borrow().is_some() {
            fail!("VPN requires one isolated controller.");
        }
        ingress.seal()?;
        self.guard.preflight_blocking()?;
        let vpn = Vpn {
            ingress,
            gateway_port,
        };
        self.vpn.replace(Some(Rc::new(vpn)));
        Ok(())
    }

    fn vpn(&self) -> Option<Rc<Vpn>> {
        self.vpn.borrow().clone()
    }

    fn seal_vpn(&self) -> Result<()> {
        self.vpn().map_or(Ok(()), |vpn| vpn.ingress.seal())
    }

    /// Every proven environment. `overrides` holds plans about to be installed, and `proof_time`
    /// judges a snapshot before the audits that will renew its proofs.
    fn vpn_snapshot(
        &self,
        vpn: &Vpn,
        overrides: &HashMap<&str, &NetworkPlan>,
        proof_time: Option<i64>,
    ) -> Result<Vec<VpnAdmission>> {
        let mut runtimes = Vec::new();
        for job in self.jobs()? {
            let Some(started) = self.running(&job.job_id) else {
                continue;
            };
            let proven = self.proofs.borrow().get(&job.job_id).and_then(|proof| {
                Rc::ptr_eq(&proof.started, &started).then_some(proof.verified_at)
            });
            let Some(verified_at) = proven.filter(|_| !self.applying(&job.event_id)) else {
                continue;
            };
            let plan = match overrides.get(job.job_id.as_str()) {
                Some(plan) => Some((*plan).clone()),
                None => self.guard_plan(&job, &started.unit)?,
            };
            let Some(plan) = plan else {
                fail!("VPN cannot admit an unguarded runtime.")
            };
            let gateway_port = vpn
                .gateway_port
                .as_ref()
                .map(|port| port(&job))
                .transpose()?;
            runtimes.push(VpnAdmission {
                job_id: job.job_id,
                event_id: job.event_id,
                team_id: job.team_id,
                unit_generation: plan.generation.clone(),
                plan,
                verified_at: proof_time.unwrap_or(verified_at),
                gateway_port,
            });
        }
        Ok(runtimes)
    }

    async fn reconcile_vpn(&self) -> Result<()> {
        let Some(vpn) = self.vpn() else {
            return Ok(());
        };
        let mut retries = 2;
        loop {
            let runtimes = self.vpn_snapshot(&vpn, &HashMap::new(), None)?;
            match vpn.ingress.reconcile(runtimes).await {
                Err(fault) if is_vpn_policy_revoked(&fault) && retries > 0 => retries -= 1,
                reconciled => return reconciled,
            }
        }
    }

    /// The team's exercises, each on its running environment. A team keeps seeing its progress on
    /// a problem whose environment lost its admission, unless the request is about that problem.
    fn play(self: &Rc<Self>, context: &Context, target: Option<&str>) -> Result<Play> {
        let mut admitted = HashMap::new();
        for job in &context.jobs {
            if job.kind()? == DefinitionKind::Application {
                let access = self.uncontained.as_ref().and_then(|own| own.access(job));
                if let Some(access) = access.filter(|_| job.status == JobStatus::Complete) {
                    let mut problem = pinned_problem(&job.definition)?;
                    problem.challenge_endpoints = access;
                    admitted.insert(job.problem_id.as_str(), problem);
                }
                continue;
            }
            match self.assert_running_guard(job) {
                Ok(()) if job.status == JobStatus::Complete => {
                    if let Some(started) = self.running(&job.job_id) {
                        admitted.insert(job.problem_id.as_str(), started.problem.clone());
                    }
                }
                Err(fault)
                    if target == Some(&job.problem_id) || !matches!(fault, Fault::Host(_)) =>
                {
                    return Err(fault);
                }
                _ => {}
            }
        }
        let mut exercises = Vec::new();
        for problem in &context.event.problems {
            exercises.push(match admitted.remove(problem.problem_id.as_str()) {
                Some(running) => (running, true),
                None => (pinned_problem(&problem.definition)?, false),
            });
        }
        let team = &context.team;
        let mut play = Play::new(&team.team_id, &team.display_name, exercises);
        if let Some(snapshot) = &team.snapshot {
            play.restore(snapshot)?;
        }
        Ok(play)
    }

    /// The environment behind an entry point, or a refusal while there is none.
    fn entry(self: &Rc<Self>, job: &Job) -> Result<Rc<Started>> {
        self.assert_running_guard(job)?;
        self.running(&job.job_id)
            .ok_or_else(|| refuse(409, NOT_RECOVERED))
    }
}

/// The one origin of a problem's Web entries; the catalog refuses problems with several.
fn web_origin(problem: &ContainerProblem) -> Result<Url> {
    let Some(url) = problem.challenge_endpoints.values().next() else {
        fail!("This problem has no participant HTTP surface.")
    };
    loopback_url(url, "challengeEndpoints")
}

#[async_trait(?Send)]
impl RuntimeEngine for DockerHostingEngine {
    /// Check a retained local container on Continue. Engines without Docker do not offer it.
    async fn container_running(&self, job: &Job) -> Result<bool> {
        let unit = self.0.recorded_unit(job)?;
        self.0.containers.is_running(&unit).await
    }
    /// Report a live outage only for an active local container challenge.
    async fn docker_unreachable(&self) -> bool {
        self.0.containers.unreachable().await
    }
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.0.problems)
    }
    fn supports_on_demand(&self) -> bool {
        true
    }
    fn host_ports(
        &self,
        definition: &Definition,
        offset: i64,
        runtime_ports: Option<&RuntimePorts>,
    ) -> Result<Vec<u16>> {
        let definition = DockerDefinition::parse(definition)?;
        let (_, ports) = remap_compose(&definition.compose_text, offset, runtime_ports)?;
        Ok(ports.into_values().collect())
    }
    fn declared_ports(&self, definition: &Definition) -> Result<Vec<u16>> {
        published_ports(&DockerDefinition::parse(definition)?.compose_text)
    }
    fn container_cost(&self, definition: &Definition) -> Result<Option<ContainerCost>> {
        let definition = DockerDefinition::parse(definition)?;
        Ok(Some(bounded_compose(&definition.compose_text)?.1))
    }

    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        self.0.start(job, retain).await
    }
    async fn recover(&self, job: &Job) -> Result<()> {
        self.0.recover(job).await
    }
    async fn stop(&self, job: &Job) -> Result<()> {
        self.0.stop(job).await
    }
    async fn pause(&self, job: &Job) -> Result<()> {
        self.0.pause(job).await
    }
    async fn resume(&self, job: &Job) -> Result<()> {
        self.0.resume(job).await
    }

    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        Ok(self.0.play(context, None)?.view(context.now))
    }
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        let target = body.get("problemId").and_then(Value::as_str);
        let mut play = self.0.play(context, target)?;
        let judge = async |submission: &Submission<'_>| {
            let job = context.job(submission.problem_id)?;
            let own = self.0.uncontained.as_ref()?;
            match job.kind() {
                Ok(DefinitionKind::Application) => {
                    let check = submission.checkpoint;
                    Some(own.verify(job, submission.text, check).await)
                }
                Ok(_) => None,
                Err(fault) => Some(Err(fault)),
            }
        };
        let response = play.submit(body, context.now, judge).await;
        play.result(response, context)
    }
    async fn hint(
        &self,
        context: &Context,
        problem_id: &str,
        hint_id: &str,
    ) -> Result<EngineResult> {
        let mut play = self.0.play(context, Some(problem_id))?;
        let response = play.hint(problem_id, hint_id, context.now);
        play.result(response, context)
    }
    fn supports_evaluate(&self) -> bool {
        true
    }
    async fn evaluate(&self, job: &Job, submission: &str) -> Result<bool> {
        self.0.assert_running_guard(job)?;
        let single =
            |started: &Rc<Started>| matches!(started.problem.scoring, Scoring::Verify { .. });
        let Some(started) = self.0.running(&job.job_id).filter(single) else {
            bail!(409, "This environment has no running single-flag verifier.")
        };
        self.0.owned(job, true).await?;
        let submission = Submission {
            text: submission,
            team_id: &job.team_id,
            problem_id: &job.problem_id,
            checkpoint: None,
        };
        Ok(verify(&started.problem.verify_url, &submission)
            .await?
            .correct)
    }

    async fn evaluate_checkpoint(
        &self,
        job: &Job,
        submission: &str,
        checkpoint: &str,
    ) -> Result<bool> {
        self.0.assert_running_guard(job)?;
        let Some(started) = self.0.running(&job.job_id) else {
            bail!(409, "No running verifier.")
        };
        if !matches!(&started.problem.scoring, Scoring::MultiVerify{checks,..} if checks.iter().any(|check| check.id==checkpoint))
        {
            bail!(400, "Choose a checkpoint in this exercise.");
        }
        self.0.owned(job, true).await?;
        let request = Submission {
            text: submission,
            team_id: &job.team_id,
            problem_id: &job.problem_id,
            checkpoint: Some(checkpoint),
        };
        Ok(verify(&started.problem.verify_url, &request).await?.correct)
    }

    fn surface(&self, job: &Job) -> Result<String> {
        let started = self.0.entry(job)?;
        Ok(origin(&web_origin(&started.problem)?))
    }
    fn surfaces(&self, job: &Job) -> Result<Option<Vec<(String, String)>>> {
        let started = self.0.entry(job)?;
        let endpoints = started.problem.challenge_endpoints.iter();
        Ok(Some(
            endpoints
                .map(|(name, url)| (name.clone(), url.clone()))
                .collect(),
        ))
    }
    /// The verifier judges answers for this host alone, so its path is never served.
    fn gateway_policy(&self, job: &Job) -> Result<Option<GatewayPolicy>> {
        let started = self.0.entry(job)?;
        let verifier = loopback_url(&started.problem.verify_url, "verifyUrl")?;
        let shared = verifier.origin() == web_origin(&started.problem)?.origin();
        Ok(Some(GatewayPolicy {
            application_routes: true,
            denied_paths: shared
                .then(|| verifier.path().to_owned())
                .into_iter()
                .collect(),
        }))
    }

    fn terminal_supported(&self, job: &Job) -> Result<bool> {
        if self.0.assert_running_guard(job).is_err() {
            return Ok(false);
        }
        let started = self.0.running(&job.job_id);
        Ok(started.is_some_and(|started| started.problem.terminal.is_some()))
    }
    async fn open_terminal(
        &self,
        job: &Job,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        self.0.assert_running_guard(job)?;
        let owned = self.0.owned(job, true).await?;
        let started = self.0.running(&job.job_id);
        let Some(terminal) = started.and_then(|started| started.problem.terminal.clone()) else {
            bail!(409, "This problem has no running participant terminal.")
        };
        let containers = &self.0.containers;
        containers
            .open_terminal(&owned.unit, &terminal.service, handlers, assert_current)
            .await
    }
    fn supports_workbench(&self) -> bool {
        true
    }
    async fn workbench(
        &self,
        job: &Job,
        action: WorkbenchAction,
        body: Option<&Value>,
    ) -> Result<Value> {
        self.0.assert_running_guard(job)?;
        self.0.owned(job, true).await?;
        let Some(started) = self.0.running(&job.job_id) else {
            bail!(409, "{NOT_RECOVERED}")
        };
        workbench::request(&started.problem.verify_url, action, body).await
    }

    fn bind_network_state(&self, state: Rc<dyn NetworkState>) -> Result<()> {
        self.0.assert_retained_isolation(&state.jobs()?)?;
        self.0.ledger.replace(Some(state));
        Ok(())
    }
    fn internet_access_availability(&self) -> Option<Value> {
        Some(match self.check_internet_access(&[]) {
            Ok(()) => json!({ "available": true }),
            Err(fault) => json!({ "available": false, "reason": fault.to_string() }),
        })
    }
    fn check_internet_access(&self, addresses: &[String]) -> Result<()> {
        if !self.0.competition_network {
            bail!(
                409,
                "Internet exceptions need the isolated native network adapter."
            );
        }
        // Includes the general preflight.
        self.0.guard.assert_internet_targets_blocking(addresses)
    }
    fn supports_internet_updates(&self) -> bool {
        true
    }
    async fn update_internet_access(
        &self,
        event_id: &str,
        problem_id: &str,
        persist: &dyn Fn() -> Result<()>,
        revoke: bool,
    ) -> Result<()> {
        self.0
            .update_internet_access(event_id, problem_id, persist, revoke)
            .await
    }
    fn network_requirement(&self, definition: &Definition) -> Result<Option<i64>> {
        let required = (self.0.competition_network || self.0.isolation_mandatory.get())
            && definition_kind(definition)? == DefinitionKind::Compose;
        Ok(required.then_some(1))
    }
    fn network_supported(&self, job: &Job) -> Result<bool> {
        let started = self.0.running(&job.job_id);
        Ok(started.is_some_and(|started| started.unit.isolated()))
    }
    async fn network_view(&self, context: &Context, problem_id: &str) -> Result<Value> {
        self.0.network_view(context, problem_id).await
    }
    fn supports_network_publication(&self) -> bool {
        true
    }
    async fn publish_network_service(
        &self,
        context: &Context,
        problem_id: &str,
        service_id: &str,
        published: bool,
    ) -> Result<()> {
        self.0
            .publish_service(context, problem_id, service_id, published)
            .await
    }
    fn supports_published_web(&self) -> bool {
        true
    }
    async fn published_web_target(
        &self,
        context: &Context,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<PublishedTarget> {
        self.0
            .published_web_target(context, own_problem_id, target)
            .await
    }
    fn audits_networks(&self) -> bool {
        true
    }
    async fn audit_networks(&self) -> Result<()> {
        self.0.audit_networks().await
    }
    async fn drain_network_checks(&self) -> Result<()> {
        self.0.drain_network_checks().await;
        Ok(())
    }
    async fn close_transports(&self) -> Result<()> {
        self.0.close_transports().await
    }
}
