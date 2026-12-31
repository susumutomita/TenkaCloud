//! A host with an in-memory clock, database and runtime.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Map, Value, json};
use tenkacloud_core::api::{ApiRequest, ApiResponse, Query};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::domain::{HostSettings, HostingDomain, SurfaceGateway};
use tenkacloud_core::engine::{
    ContainerCost, NetworkRetention, NetworkState, Probe, ProbeOptions, ProbeResult, Retain,
    RuntimeEngine, WorkbenchAction,
};
use tenkacloud_core::error::{Fault, Result, WorkbenchFailure, refuse};
use tenkacloud_core::model::{
    Context, EngineResult, Job, Problem, Runtime, RuntimePorts, ScoreEvent, Team, Verdict,
};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::store::HostStore;
use tenkacloud_sqlite::LocalDatabase;

pub const START: i64 = 1_790_985_600_000;
pub const MASTER_KEY: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";

pub struct TestPlatform {
    pub now: Cell<i64>,
    pub log: RefCell<Vec<String>>,
    pub bound: RefCell<HashSet<u16>>,
}

impl TestPlatform {
    pub fn start() -> Rc<Self> {
        Rc::new(Self {
            now: Cell::new(START),
            log: RefCell::default(),
            bound: RefCell::default(),
        })
    }
}

impl Platform for TestPlatform {
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).unwrap_or_else(|error| panic!("{error}"));
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
    fn sleep(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::task::yield_now())
    }
    fn ports_free(&self, ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        let free = ports.iter().all(|port| !self.bound.borrow().contains(port));
        Box::pin(async move { free })
    }
}

/// One published port and one flag per problem; every lifecycle call is recorded.
#[derive(Default)]
pub struct FakeEngine {
    pub problems: RefCell<Rc<Vec<Problem>>>,
    pub calls: RefCell<Vec<String>>,
    /// Operations that fail, as `start`, `stop`, `pause`, `resume` or `recover`.
    pub failing: RefCell<HashSet<String>>,
    pub on_demand: Cell<bool>,
    /// Whether it judges for CTFd, edits files in containers and changes Internet permissions.
    pub extras: Cell<bool>,
    /// Runs once, after the engine finished an action and before the host reads its state again.
    pub meanwhile: RefCell<Option<Box<dyn FnOnce()>>>,
    /// The ledger, in which a lifecycle call that is given a `route` stores it.
    pub ledger: RefCell<Option<Rc<dyn NetworkState>>>,
    pub route: RefCell<Option<String>>,
}

impl FakeEngine {
    pub fn with(ids: &[&str]) -> Rc<Self> {
        let problems = ids.iter().map(|id| docker_problem(id)).collect();
        Rc::new(Self {
            problems: RefCell::new(Rc::new(problems)),
            ..Self::default()
        })
    }
    fn finished(&self) {
        let meanwhile = self.meanwhile.take();
        meanwhile.into_iter().for_each(|act| act());
    }
    fn record(&self, operation: &str, job: &Job) -> Result<()> {
        self.calls
            .borrow_mut()
            .push(format!("{operation} {}", job.problem_id));
        if let (Some(ledger), Some(route)) = (&*self.ledger.borrow(), &*self.route.borrow()) {
            ledger.retain(&[NetworkRetention {
                job_id: job.job_id.clone(),
                unit: format!("{route}-{operation}"),
                status: None,
                error: None,
            }])?;
        }
        if self.failing.borrow().contains(operation) {
            return Err(Fault::internal(format!("{operation} failed")));
        }
        Ok(())
    }
}

pub fn docker_problem(id: &str) -> Problem {
    let definition = json!({
        "metadata": {}, "scoreFloor": 0,
        "problem": { "scoring": { "kind": "verify" } },
    });
    let problem = json!({ "problemId": id, "name": id, "definition": definition.to_string() });
    serde_json::from_value(problem).unwrap_or_else(|error| panic!("{error}"))
}

fn result(context: &Context, events: Vec<ScoreEvent>, body: Value) -> EngineResult {
    let Value::Object(body) = body else {
        panic!("object")
    };
    EngineResult {
        status: 200,
        body,
        snapshot: context.team.snapshot.clone(),
        score: context.team.score,
        completed_problems: tenkacloud_core::score::solved_problems(&events),
        score_events: events,
    }
}

#[async_trait(?Send)]
impl RuntimeEngine for FakeEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.problems.borrow())
    }
    fn bind_network_state(&self, state: Rc<dyn NetworkState>) -> Result<()> {
        self.ledger.replace(Some(state));
        Ok(())
    }
    fn supports_on_demand(&self) -> bool {
        self.on_demand.get()
    }
    fn host_ports(
        &self,
        _definition: &Definition,
        offset: i64,
        ports: Option<&RuntimePorts>,
    ) -> Result<Vec<u16>> {
        Ok(match ports {
            Some(ports) => ports.values().copied().collect(),
            None => vec![u16::try_from(18080 + offset).map_err(|_| Fault::internal("port"))?],
        })
    }
    fn container_cost(&self, _definition: &Definition) -> Result<Option<ContainerCost>> {
        Ok(Some(ContainerCost {
            services: 1,
            memory_mib: 256,
        }))
    }
    fn declared_ports(&self, _definition: &Definition) -> Result<Vec<u16>> {
        Ok(vec![18080])
    }
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        retain(Some(format!(
            "unit-{}-{}",
            job.job_id,
            self.calls.borrow().len()
        )))?;
        tokio::task::yield_now().await;
        self.record("start", job)
    }
    async fn recover(&self, job: &Job) -> Result<()> {
        self.record("recover", job)
    }
    async fn stop(&self, job: &Job) -> Result<()> {
        self.record("stop", job)
    }
    async fn pause(&self, job: &Job) -> Result<()> {
        self.record("pause", job)
    }
    async fn resume(&self, job: &Job) -> Result<()> {
        self.record("resume", job)
    }
    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        let problems = context.event.problems.iter().map(|problem| {
            json!({
                "problemId": problem.problem_id,
                "instructions": "Open http://127.0.0.1:18080/",
                "writeup": "answer",
            })
        });
        let mut view = Map::new();
        view.insert("problems".into(), problems.collect());
        view.insert("totalScore".into(), context.team.score.into());
        Ok(view)
    }
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        tokio::task::yield_now().await;
        let id = body["problemId"].as_str().unwrap_or("");
        let Some(job) = context.job(id) else {
            return Err(refuse(404, "Unknown problem."));
        };
        let correct = body["flag"] == "right";
        let at = tenkacloud_core::js::iso(context.now);
        let mut events = context.team.score_events.clone();
        let entry = if correct {
            ScoreEvent::new(&job.job_id, id, "flag", 100.0, at)
        } else {
            ScoreEvent::new(&job.job_id, id, "flag-wrong", -10.0, at).with_result(Verdict::Wrong)
        };
        events.insert(0, entry);
        self.finished();
        Ok(result(
            context,
            events,
            json!({ "correct": correct, "totalScore": 0 }),
        ))
    }
    async fn hint(&self, context: &Context, id: &str, hint: &str) -> Result<EngineResult> {
        let Some(job) = context.job(id).filter(|_| hint == "one") else {
            return Err(refuse(404, "Unknown hint."));
        };
        let at = tenkacloud_core::js::iso(context.now);
        let mut events = context.team.score_events.clone();
        events.insert(0, ScoreEvent::new(&job.job_id, id, "hint", -5.0, at));
        self.finished();
        let body = json!({ "hintId": hint, "content": "Look closer.", "totalScore": 0 });
        Ok(result(context, events, body))
    }
    fn supports_evaluate(&self) -> bool {
        self.extras.get()
    }
    async fn evaluate(&self, _: &Job, submission: &str) -> Result<bool> {
        self.finished();
        Ok(submission == "right")
    }
    fn supports_workbench(&self) -> bool {
        self.extras.get()
    }
    async fn workbench(
        &self,
        job: &Job,
        action: WorkbenchAction,
        body: Option<&Value>,
    ) -> Result<Value> {
        self.finished();
        if self.failing.borrow().contains("workbench") {
            return Err(Fault::Workbench(WorkbenchFailure::Unavailable));
        }
        Ok(json!({ "id": job.problem_id, "action": action.as_str(), "body": body }))
    }
    fn internet_access_availability(&self) -> Option<Value> {
        self.extras.get().then(|| json!({ "available": true }))
    }
    fn check_internet_access(&self, addresses: &[String]) -> Result<()> {
        if self.failing.borrow().contains("internet") {
            return Err(refuse(
                409,
                format!("{} is protected.", addresses.join(", ")),
            ));
        }
        Ok(())
    }
    fn supports_internet_updates(&self) -> bool {
        self.extras.get()
    }
    async fn update_internet_access(
        &self,
        _event_id: &str,
        problem_id: &str,
        persist: &dyn Fn() -> Result<()>,
        revoke: bool,
    ) -> Result<()> {
        let change = if revoke { "revoke" } else { "grant" };
        self.calls
            .borrow_mut()
            .push(format!("{change} {problem_id}"));
        persist()
    }
    fn surface(&self, job: &Job) -> Result<String> {
        Ok(format!("http://127.0.0.1:{}/start?a=1", 18080 + job.offset))
    }
}

pub struct NoProbe;

#[async_trait(?Send)]
impl Probe for NoProbe {
    async fn probe(&self, _url: &str, _options: ProbeOptions) -> ProbeResult {
        ProbeResult::default()
    }
}

#[derive(Default)]
pub struct Links(pub RefCell<Vec<String>>);

#[async_trait(?Send)]
impl SurfaceGateway for Links {
    async fn link(&self, job: &Job, _team: &Team, path: &str) -> Result<String> {
        Ok(format!(
            "http://gateway.test:{}{path}",
            5200 + job.offset / 1000
        ))
    }
    async fn close(&self, job_id: &str) -> Result<()> {
        self.0.borrow_mut().push(job_id.to_owned());
        Ok(())
    }
}

struct OnePlugin(Rc<dyn HostPlugin>);

impl PluginLoader for OnePlugin {
    fn load(&self, _definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        Ok(Rc::clone(&self.0))
    }
}

pub struct Host {
    pub host: Rc<HostingDomain>,
    pub store: Rc<HostStore>,
    pub platform: Rc<TestPlatform>,
    pub engine: Rc<FakeEngine>,
    pub links: Rc<Links>,
    pub organizer: String,
}

pub struct Entrant {
    pub team_id: String,
    pub login_key: String,
    pub session: String,
}

pub fn request(method: &str, path: &str, token: &str, body: Option<Value>) -> ApiRequest {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    ApiRequest {
        method: method.into(),
        path: path.into(),
        query: Query::parse(query),
        body: body.or_else(|| (method != "GET").then(|| json!({}))),
        token: token.into(),
        nonce: None,
        external_evaluation_trusted: false,
    }
}

/// The refusal an operation answered with, as `(status, kind, message)`.
pub fn refusal(result: Result<ApiResponse>) -> (u16, String, String) {
    match result {
        Err(Fault::Host(error)) => (error.status, error.kind, error.message),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

impl Host {
    pub async fn start(engine: Rc<FakeEngine>) -> Result<Self> {
        let database: Rc<dyn SqlDatabase> = Rc::new(LocalDatabase::memory()?);
        Self::open(engine, database, TestPlatform::start()).await
    }

    pub async fn start_local_play(engine: Rc<FakeEngine>) -> Result<Self> {
        let database: Rc<dyn SqlDatabase> = Rc::new(LocalDatabase::memory()?);
        let settings = HostSettings {
            local_play: true,
            ..HostSettings::new(MASTER_KEY)
        };
        Self::serve_with_settings(
            Rc::clone(&engine) as _,
            engine,
            database,
            TestPlatform::start(),
            settings,
        )
        .await
    }

    pub async fn open(
        engine: Rc<FakeEngine>,
        database: Rc<dyn SqlDatabase>,
        platform: Rc<TestPlatform>,
    ) -> Result<Self> {
        let runtime = Rc::clone(&engine) as Rc<dyn RuntimeEngine>;
        Self::serve(runtime, engine, database, platform).await
    }

    /// Serves `runtime`, of which `engine` is the part that runs containers.
    pub async fn serve(
        runtime: Rc<dyn RuntimeEngine>,
        engine: Rc<FakeEngine>,
        database: Rc<dyn SqlDatabase>,
        platform: Rc<TestPlatform>,
    ) -> Result<Self> {
        Self::serve_with_settings(
            runtime,
            engine,
            database,
            platform,
            HostSettings::new(MASTER_KEY),
        )
        .await
    }

    pub async fn serve_with_settings(
        runtime: Rc<dyn RuntimeEngine>,
        engine: Rc<FakeEngine>,
        database: Rc<dyn SqlDatabase>,
        platform: Rc<TestPlatform>,
        settings: HostSettings,
    ) -> Result<Self> {
        let store = Rc::new(HostStore::open(database)?);
        let host = HostingDomain::new(
            Rc::clone(&store),
            runtime,
            Rc::clone(&platform) as Rc<dyn Platform>,
            Rc::new(NoProbe),
            settings,
        )?;
        let links = Rc::new(Links::default());
        host.connect_surfaces(Rc::clone(&links) as Rc<dyn SurfaceGateway>);
        host.recover().await?;
        let mut fresh = [0_u8; 32];
        platform.random(&mut fresh);
        let key = store.rotate_organizer_key(fresh)?;
        let login = request("POST", "/host/login", "", Some(json!({ "key": key })));
        let session = host.admin(login).await?.body;
        let organizer = session["accessToken"].as_str().unwrap_or("").to_owned();
        Ok(Self {
            host,
            store,
            platform,
            engine,
            links,
            organizer,
        })
    }

    /// A process that offers the Battle `id` of `plugin` and the container exercise `alpha`.
    pub async fn with_battle(
        id: &str,
        plugin: Rc<dyn HostPlugin>,
        database: &Rc<LocalDatabase>,
        platform: &Rc<TestPlatform>,
    ) -> Result<Self> {
        let definition = json!({ "kind": "coordination", "metadata": {} }).to_string();
        let battle = json!({ "problemId": id, "name": "Duel", "definition": definition });
        let battle = Problem {
            runtime: Some(Runtime::Coordination),
            ..serde_json::from_value(battle)?
        };
        let docker = FakeEngine::with(&["alpha"]);
        let engine = CompetitionEngine::new(CompetitionParts {
            docker: Rc::clone(&docker) as _,
            offers_docker: true,
            cloud: None,
            clouds: None,
            applications: None,
            battles: vec![battle],
            plugins: Rc::new(OnePlugin(plugin)),
            submissions: Vec::new(),
            warnings: Vec::new(),
            left_out: Vec::new(),
        })?;
        let database = Rc::clone(database) as Rc<dyn SqlDatabase>;
        Self::serve(Rc::new(engine), docker, database, Rc::clone(platform)).await
    }

    /// The same database served by a new process.
    pub async fn restart(self, database: Rc<dyn SqlDatabase>) -> Result<Self> {
        self.host.drain().await?;
        let Self {
            platform, engine, ..
        } = self;
        Self::open(engine, database, platform).await
    }

    pub fn advance(&self, milliseconds: i64) {
        self.platform
            .now
            .set(self.platform.now.get() + milliseconds);
    }

    pub async fn admin(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<ApiResponse> {
        self.host
            .admin(request(method, path, &self.organizer, body))
            .await
    }

    pub async fn play(
        &self,
        entrant: &Entrant,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<ApiResponse> {
        self.host
            .participant(request(method, path, &entrant.session, body))
            .await
    }

    pub async fn sign_in(&self, login_key: &str) -> Result<String> {
        let exchange = request("POST", "/portal/session", login_key, None);
        let body = self.host.participant(exchange).await?.body;
        Ok(body["token"].as_str().unwrap_or("").to_owned())
    }

    pub async fn create(
        &self,
        problems: &[&str],
        slugs: &[&str],
    ) -> Result<(String, Vec<Entrant>)> {
        let body = json!({
            "name": "Match",
            "teams": slugs.iter().map(|slug| json!({ "internalSlug": slug })).collect::<Vec<_>>(),
            "problems": problems.iter().map(|id| json!({ "problemId": id })).collect::<Vec<_>>(),
        });
        let created = self.admin("POST", "/events", Some(body)).await?;
        assert_eq!(created.status, 201);
        let mut entrants = Vec::new();
        for team in created.body["teams"].as_array().into_iter().flatten() {
            let login_key = team["teamLoginKey"].as_str().unwrap_or("").to_owned();
            entrants.push(Entrant {
                team_id: team["teamId"].as_str().unwrap_or("").to_owned(),
                session: self.sign_in(&login_key).await?,
                login_key,
            });
        }
        Ok((
            created.body["eventId"].as_str().unwrap_or("").to_owned(),
            entrants,
        ))
    }

    pub async fn deploy(&self, event: &str) -> Result<ApiResponse> {
        let answer = self
            .admin("POST", &format!("/events/{event}/deploy"), None)
            .await?;
        self.host.drain().await?;
        Ok(answer)
    }

    pub async fn start_event(&self, event: &str) -> Result<()> {
        let body = Some(json!({ "startNow": true }));
        self.admin("PATCH", &format!("/events/{event}/schedule"), body)
            .await?;
        Ok(())
    }

    pub fn calls(&self) -> Vec<String> {
        std::mem::take(&mut *self.engine.calls.borrow_mut())
    }

    pub fn statuses(&self, event: &str) -> Result<BTreeMap<String, usize>> {
        let mut statuses = BTreeMap::new();
        for job in self.store.event_jobs(event)? {
            *statuses.entry(job.status.as_str().to_owned()).or_default() += 1;
        }
        Ok(statuses)
    }
}

/// Runs a test on the single thread the domain is written for.
pub fn run(test: impl Future<Output = Result<()>>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = runtime.unwrap_or_else(|error| panic!("{error}"));
    let result = tokio::task::LocalSet::new().block_on(&runtime, test);
    result.unwrap_or_else(|error| panic!("{error}"));
}
