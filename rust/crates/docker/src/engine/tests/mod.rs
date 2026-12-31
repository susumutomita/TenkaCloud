//! The engine against a machine that only records what it is asked. Files, plans and ledger
//! records are real.

mod halts;
mod internet;
mod isolation;
mod lifecycle;
mod publications;

use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use futures_util::FutureExt;
use tenkacloud_core::engine::{InternetAccessGrant, NetworkRetention};
use tenkacloud_core::model::HostedEvent;
use tenkacloud_network::{
    InventoryError, NetworkSubnets, PublicEndpoint, RelayRequest, RelayTarget,
    allocate_network_subnets, egress_compose_source,
};
use tokio::sync::Semaphore;
use tokio::task::LocalSet;

use super::*;
use crate::compatibility::NativeRequirement;
use crate::compose::{ComposeAction, Variables};
use crate::definition::docker_catalog_at;
use crate::writable::COPIES;

const COMPOSE: &str = "services:
  web:
    image: synthetic
    environment: { FLAG_SEED: '${FLAG_SEED}' }
    ports: ['127.0.0.1:18080:8080']
  api: { image: synthetic }
  shell: { build: { context: ., target: participant }, volumes: ['./state:/state'] }
  verifier:
    image: synthetic
    ports: ['127.0.0.1:18081:8081']
";
const POOL: &str = "10.247.0.0/22";

type Hook = Rc<dyn Fn(String) -> LocalBoxFuture<'static, Result<()>>>;
type Endpoints = Rc<dyn Fn(&NetworkPlan, &str, u16) -> Vec<PublicEndpoint>>;

/// Docker, the firewall, the VPN and the clock of a host that does not exist.
#[derive(Default)]
struct Machine {
    /// Every operation and the project it was about.
    calls: RefCell<Vec<(&'static str, String)>>,
    hooks: RefCell<HashMap<&'static str, Hook>>,
    /// The rules last installed or published for each project.
    rules: RefCell<HashMap<String, NetworkPlan>>,
    variables: RefCell<Variables>,
    endpoints: RefCell<Option<Endpoints>>,
    /// What other programs on the host occupy.
    routes: RefCell<Vec<String>>,
    stopped: Cell<bool>,
    /// The projects with containers, which the guard refuses to take for stopped ones.
    up: RefCell<HashSet<String>>,
    now: Cell<i64>,
    log: RefCell<Vec<String>>,
}

impl Machine {
    async fn step(&self, action: &'static str, project: &str) -> Result<()> {
        self.calls.borrow_mut().push((action, project.to_owned()));
        let hook = self.hooks.borrow().get(action).cloned();
        match hook {
            Some(hook) => hook(project.to_owned()).await,
            None => Ok(()),
        }
    }
    fn on<F>(&self, action: &'static str, hook: impl Fn(String) -> F + 'static)
    where
        F: Future<Output = Result<()>> + 'static,
    {
        let hook: Hook = Rc::new(move |project| hook(project).boxed_local());
        self.hooks.borrow_mut().insert(action, hook);
    }
    fn fail(&self, action: &'static str, message: &'static str) {
        self.on(
            action,
            move |_| async move { Err(Fault::internal(message)) },
        );
    }
    fn succeed(&self, action: &'static str) {
        self.hooks.borrow_mut().remove(action);
    }
    /// Holds the operation until the returned gate receives a permit for each call.
    fn hold(&self, action: &'static str) -> Rc<Semaphore> {
        let gate = Rc::new(Semaphore::new(0));
        let held = Rc::clone(&gate);
        self.on(action, move |_| {
            let held = Rc::clone(&held);
            async move {
                held.acquire().await.unwrap().forget();
                Ok(())
            }
        });
        gate
    }
    fn actions(&self) -> Vec<&'static str> {
        self.calls
            .borrow()
            .iter()
            .map(|(action, _)| *action)
            .collect()
    }
    fn count(&self, action: &str) -> usize {
        self.actions()
            .iter()
            .filter(|call| **call == action)
            .count()
    }
    fn position(&self, action: &str) -> Option<usize> {
        self.actions().iter().position(|call| *call == action)
    }
    fn forget(&self) {
        self.calls.borrow_mut().clear();
    }
    async fn until(&self, action: &str) {
        eventually(|| self.count(action) > 0).await;
    }
}

async fn eventually(done: impl Fn() -> bool) {
    let waiting = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap();
}

/// A host port that no other test uses, below those the system hands out itself.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Lets everything run that can.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(5)).await;
}

struct Host(Rc<Machine>);

#[async_trait(?Send)]
impl Containers for Host {
    async fn unreachable(&self) -> bool {
        self.0.step("probe", "").await.is_err()
    }
    async fn assert_available(&self, requirement: Option<&NativeRequirement>) -> Result<()> {
        assert!(requirement.is_none());
        self.0.step("available", "").await
    }
    async fn run(
        &self,
        unit: &ComposeUnit,
        action: ComposeAction,
        variables: &Variables,
    ) -> Result<()> {
        self.0.variables.replace(variables.clone());
        let action = match action {
            ComposeAction::Up => "compose-up",
            ComposeAction::Down => "compose-down",
            ComposeAction::Stop => "compose-stop",
            ComposeAction::Restart => "compose-restart",
        };
        let project = &unit.compose_project_name;
        if matches!(action, "compose-up" | "compose-restart") {
            self.0.up.borrow_mut().insert(project.clone());
        }
        self.0.step(action, project).await?;
        if matches!(action, "compose-down" | "compose-stop") {
            self.0.up.borrow_mut().remove(project);
        }
        Ok(())
    }
    async fn empty_copies(&self, unit: &ComposeUnit) -> Result<()> {
        self.0
            .step("empty-copies", &unit.compose_project_name)
            .await?;
        let copies = unit.compose_path.with_file_name(COPIES);
        let opened = std::process::Command::new("chmod")
            .args(["-R", "u+rwx"])
            .arg(copies)
            .status();
        assert!(opened.unwrap().success());
        Ok(())
    }
    async fn is_running(&self, _: &ComposeUnit) -> Result<bool> {
        Ok(!self.0.stopped.get())
    }
    async fn ready(&self, url: &str) -> Result<()> {
        self.0.step("ready", url).await
    }
    async fn open_terminal(
        &self,
        _: &ComposeUnit,
        _: &str,
        _: Rc<dyn TerminalHandlers>,
        _: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        fail!("no terminal here")
    }
}

#[async_trait(?Send)]
impl Guard for Host {
    fn preflight_blocking(&self) -> Result<()> {
        Ok(())
    }
    fn assert_internet_targets_blocking(&self, _: &[String]) -> Result<()> {
        Ok(())
    }
    async fn preflight(&self) -> Result<()> {
        self.0.step("preflight", "").await
    }
    async fn occupied_routes(&self, _: Option<&NetworkPlan>) -> Result<Vec<String>> {
        Ok(self.0.routes.borrow().clone())
    }
    async fn occupied_docker_subnets(&self) -> Result<Vec<String>, InventoryError> {
        let inventory = self.0.step("inventory", "").await;
        inventory.map_err(InventoryError::Invalid)?;
        Ok(Vec::new())
    }
    async fn install(&self, plan: &NetworkPlan) -> Result<()> {
        let rules = plan.clone();
        self.0
            .rules
            .borrow_mut()
            .insert(plan.project.clone(), rules);
        self.0.step("install", &plan.project).await
    }
    async fn remove(&self, plan: &NetworkPlan) -> Result<()> {
        self.0.step("remove", &plan.project).await
    }
    async fn audit(&self, plan: &NetworkPlan) -> Result<()> {
        self.0.step("audit", &plan.project).await
    }
    async fn quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        self.0.step("quarantine", &plan.project).await
    }
    async fn reset_stopped(&self, plan: &NetworkPlan) -> Result<()> {
        self.0.step("reset", &plan.project).await?;
        if self.0.up.borrow().contains(&plan.project) {
            fail!("Owned workloads must be stopped before a guard recovery.");
        }
        Ok(())
    }
    async fn stop_owned(&self, plan: &NetworkPlan) -> Result<()> {
        self.0.step("stop-owned", &plan.project).await?;
        self.0.up.borrow_mut().remove(&plan.project);
        Ok(())
    }
    async fn publish(&self, plan: &NetworkPlan, previous: &NetworkPlan) -> Result<()> {
        assert_eq!(plan.generation, previous.generation);
        let rules = plan.clone();
        self.0
            .rules
            .borrow_mut()
            .insert(plan.project.clone(), rules);
        self.0.step("publish", &plan.project).await
    }
    async fn endpoints(
        &self,
        plan: &NetworkPlan,
        service: &str,
        port: u16,
    ) -> Result<Vec<PublicEndpoint>> {
        self.0.step("endpoints", &plan.project).await?;
        let endpoints = self.0.endpoints.borrow().clone();
        Ok(endpoints.map_or_else(Vec::new, |endpoints| endpoints(plan, service, port)))
    }
    async fn relay_target(
        &self,
        request: &RelayRequest,
        _: Option<&RelayTarget>,
    ) -> Result<RelayTarget> {
        self.0.step("relay-target", &request.project).await?;
        Ok(RelayTarget {
            host: "127.0.0.1".into(),
            port: 1,
            identity: "synthetic".into(),
        })
    }
}

#[async_trait(?Send)]
impl Ingress for Host {
    fn seal(&self) -> Result<()> {
        self.0.calls.borrow_mut().push(("vpn-seal", String::new()));
        let failing = self.0.hooks.borrow().contains_key("vpn-seal");
        if failing {
            fail!("Injected VPN seal failure");
        }
        Ok(())
    }
    fn validate(&self, _: &[VpnAdmission], _: i64) -> Result<()> {
        let failing = self.0.hooks.borrow().contains_key("vpn-validate");
        if failing {
            fail!("VPN rule budget exceeded");
        }
        Ok(())
    }
    async fn reconcile(&self, runtimes: Vec<VpnAdmission>) -> Result<()> {
        let admitted: Vec<&str> = runtimes
            .iter()
            .map(|runtime| runtime.job_id.as_str())
            .collect();
        self.0.step("vpn-reconcile", &admitted.join(",")).await
    }
}

impl Platform for Host {
    fn now(&self) -> i64 {
        self.0.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        out.fill(0xab);
    }
    fn log(&self, message: &str) {
        self.0.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        tokio::time::sleep(Duration::from_millis(milliseconds)).boxed_local()
    }
    fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
        async { true }.boxed_local()
    }
}

/// The host ledger, in memory.
struct Ledger {
    machine: Rc<Machine>,
    jobs: RefCell<Vec<Job>>,
    grants: RefCell<Vec<InternetAccessGrant>>,
    full: Cell<bool>,
}

impl NetworkState for Ledger {
    fn internet_grant(
        &self,
        event_id: &str,
        problem_id: &str,
    ) -> Result<Option<InternetAccessGrant>> {
        let grants = self.grants.borrow();
        let mut grants = grants.iter();
        Ok(grants
            .find(|grant| grant.event_id == event_id && grant.problem_id == problem_id)
            .cloned())
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        Ok(self.jobs.borrow().clone())
    }
    fn retain(&self, updates: &[NetworkRetention]) -> Result<()> {
        self.machine
            .calls
            .borrow_mut()
            .push(("retain", String::new()));
        if self.full.get() {
            fail!("Synthetic disk full");
        }
        for update in updates {
            let mut job = self.job(&update.job_id);
            job.unit = Some(update.unit.clone());
            job.status = update.status.unwrap_or(job.status);
            job.error = update.error.clone().or(job.error);
            self.put(job);
        }
        Ok(())
    }
}

impl Ledger {
    fn job(&self, job_id: &str) -> Job {
        let jobs = self.jobs.borrow();
        jobs.iter()
            .find(|job| job.job_id == job_id)
            .unwrap()
            .clone()
    }
    fn put(&self, job: Job) {
        let mut jobs = self.jobs.borrow_mut();
        jobs.retain(|known| known.job_id != job.job_id);
        jobs.push(job);
    }
    fn revoke(&self) -> Result<()> {
        self.grants.borrow_mut().clear();
        Ok(())
    }
}

/// What an environment of the fixture additionally declares.
#[derive(Default, Clone, Copy)]
struct Extra {
    /// Declared and, for a running environment, published HTTP services.
    publications: u16,
    /// An approved Internet request.
    egress: bool,
}

struct Fixture {
    _directory: tempfile::TempDir,
    data: PathBuf,
    machine: Rc<Machine>,
    ledger: Rc<Ledger>,
    engine: DockerHostingEngine,
}

fn catalog(root: &std::path::Path) -> Vec<Problem> {
    let problems = root.join("problems");
    let directory = problems.join("challenges/sample");
    fs::create_dir_all(directory.join("local")).unwrap();
    let metadata = json!({
        "name": "Sample", "category": "Challenge",
        "runtime": {
            "provider": "docker", "engine": "compose", "entry": "local/docker-compose.yml",
            "challengeEndpoints": { "Web": "http://127.0.0.1:18080/app" },
            "verifyUrl": "http://127.0.0.1:18081/verify",
            "secretEnv": ["FLAG_SEED"],
            "terminal": { "service": "shell" },
        },
        "scoring": { "kind": "verify", "points": 100 },
    });
    fs::write(directory.join("metadata.json"), metadata.to_string()).unwrap();
    fs::write(directory.join("local/docker-compose.yml"), COMPOSE).unwrap();
    docker_catalog_at(&[problems]).unwrap()
}

impl Fixture {
    fn new() -> Self {
        Self::with(Some(POOL), true)
    }

    fn with(pool: Option<&str>, competition_network: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let machine = Rc::new(Machine::default());
        machine.now.set(1000);
        let data = directory.path().join("host");
        let hosting = DockerHosting {
            problems: catalog(directory.path()),
            data: data.clone(),
            network_pool: pool.map(str::to_owned),
            competition_network,
            uncontained: None,
        };
        let host = || Rc::new(Host(Rc::clone(&machine)));
        let engine = DockerHostingEngine::with(hosting, host(), host(), host());
        let ledger = Rc::new(Ledger {
            machine: Rc::clone(&machine),
            jobs: RefCell::default(),
            grants: RefCell::default(),
            full: Cell::default(),
        });
        engine.bind_network_state(Rc::clone(&ledger) as _).unwrap();
        Self {
            _directory: directory,
            data,
            machine,
            ledger,
            engine,
        }
    }

    fn engine(&self) -> &Rc<Engine> {
        &self.engine.0
    }

    fn definition(&self, extra: Extra) -> String {
        let definition = &self.engine.catalog()[0].definition;
        if extra.publications == 0 && !extra.egress {
            return definition.to_string();
        }
        let mut definition: Value = serde_json::from_str(definition).unwrap();
        if extra.publications > 0 {
            let service = |index: u16| {
                json!({ "id": format!("public-{index}"), "service": "api", "port": 8000 + index,
                    "purpose": "Synthetic", "applicationProtocol": "http" })
            };
            definition["problem"]["publicServices"] =
                (0..extra.publications).map(service).collect();
        }
        if extra.egress {
            let request = json!({ "id": "upstream", "service": "web", "destination": "8.8.8.8",
                "port": 443, "purpose": "Synthetic upstream" });
            definition["problem"]["internetAccess"] = json!([request]);
            let pinned = self.data.parent().unwrap().join("pinned");
            fs::create_dir_all(&pinned).unwrap();
            let digest = tenkacloud_catalog::compute_content_digest(&pinned).unwrap();
            definition["catalogSnapshot"] = json!({ "root": pinned, "digest": digest });
            let grant = InternetAccessGrant {
                event_id: "event".into(),
                problem_id: "sample".into(),
                definition_digest: digest,
                request_ids: vec!["upstream".into()],
                granted_at: "2026-10-16T00:00:00Z".into(),
            };
            self.ledger.grants.replace(vec![grant]);
        }
        definition.to_string()
    }

    /// A job that was accepted but not started.
    fn pending(&self, name: &str, extra: Extra) -> Job {
        let ports = json!({ "18080": free_port(), "18081": free_port() });
        let isolated = self.engine().competition_network.then_some(1);
        let job = json!({
            "jobId": name, "eventId": "event", "teamId": name, "problemId": "sample",
            "definition": self.definition(extra), "offset": 0, "runtimePorts": ports,
            "status": "IN_PROGRESS", "unit": null, "networkIsolationVersion": isolated,
        });
        let job: Job = serde_json::from_value(job).unwrap();
        self.ledger.put(job.clone());
        job
    }

    /// A job whose environment runs and is admitted.
    async fn running(&self, name: &str, extra: Extra) -> Job {
        let mut job = self.pending(name, extra);
        job.status = JobStatus::Complete;
        job.deployed_at = Some(1);
        let subnets = self.subnets(&job, extra);
        let planned = self
            .engine()
            .plan(&job, false, Some(subnets), true)
            .unwrap();
        let mut started = planned.started;
        if extra.publications > 0 {
            let ids = (0..extra.publications).map(|index| format!("public-{index}"));
            started.unit.published_service_ids = Some(ids.collect());
        }
        fs::write(&started.unit.compose_path, planned.compose_text).unwrap();
        let project = started.unit.compose_project_name.clone();
        self.machine.up.borrow_mut().insert(project);
        job.unit = Some(started.unit.text().unwrap());
        self.ledger.put(job.clone());
        self.engine()
            .admit_running(&job, Rc::new(started))
            .await
            .unwrap();
        job
    }

    fn subnets(&self, job: &Job, extra: Extra) -> NetworkSubnets {
        let definition = DockerDefinition::parse(&job.definition).unwrap();
        let egress = if extra.egress {
            vec!["web".to_owned()]
        } else {
            vec![]
        };
        let source = egress_compose_source(&definition.compose_text, &egress).unwrap();
        let mut reservations = self.engine().reservations.borrow_mut();
        let occupied: Vec<String> = reservations.values().flatten().cloned().collect();
        let subnets = allocate_network_subnets(&source, POOL, &occupied).unwrap();
        reservations.insert(job.job_id.clone(), subnets.values().cloned().collect());
        subnets
    }

    /// Starts `job` as the host does, recording each retained unit.
    async fn start(&self, job: &Job) -> (Result<()>, Vec<Option<ComposeUnit>>) {
        let mut retained = Vec::new();
        let mut retain = |unit: Option<String>| {
            retained.push(
                unit.as_deref()
                    .map(|unit| ComposeUnit::parse(unit).unwrap()),
            );
            let mut job = self.ledger.job(&job.job_id);
            job.unit = unit;
            self.ledger.put(job);
            Ok(())
        };
        let started = self.engine.start(job, &mut retain).await;
        if started.is_ok() {
            let mut job = self.ledger.job(&job.job_id);
            job.status = JobStatus::Complete;
            self.ledger.put(job);
        }
        (started, retained)
    }

    /// The host port that the job's web service was given.
    fn web_port(&self, job: &Job) -> u16 {
        self.ledger.job(&job.job_id).runtime_ports.unwrap()["18080"]
    }

    fn compose_path(&self, job: &Job) -> PathBuf {
        ComposeUnit::of(job).unwrap().unwrap().compose_path
    }

    fn admitted(&self, job: &Job) -> bool {
        self.engine.terminal_supported(job).unwrap()
    }

    fn status(&self, job: &Job) -> JobStatus {
        self.ledger.job(&job.job_id).status
    }

    fn context(&self, job: &Job) -> Context {
        let event = json!({
            "eventId": "event", "name": "Synthetic", "status": "READY", "createdAt": "2026-10-14",
            "updatedAt": "2026-10-14", "expiresAt": 1, "scoringLocked": false,
            "scoreboardFreezeMinutes": 0, "problems": *self.engine.catalog(),
        });
        let event: HostedEvent = serde_json::from_value(event).unwrap();
        let team = json!({
            "teamId": job.team_id, "eventId": "event", "internalSlug": "a", "displayName": "Team A",
            "loginKey": "synthetic", "snapshot": null, "score": 0, "completedProblems": 0,
            "scoreEvents": [],
        });
        Context {
            event,
            team: serde_json::from_value(team).unwrap(),
            jobs: vec![self.ledger.job(&job.job_id)],
            now: 1000,
        }
    }
}

/// Runs a test on one thread, as the host does.
fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(LocalSet::new().run_until(test));
}
