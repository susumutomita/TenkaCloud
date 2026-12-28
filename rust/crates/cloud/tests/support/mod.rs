//! A host connected to a [`Simulator`], with its keys and SQLite database in a private directory.
#![allow(dead_code, reason = "each test binary uses a part of this module")]
#![allow(clippy::unwrap_used, reason = "fixtures fail loudly")]

pub mod clouds;
#[path = "../../../worker/src/containers.rs"]
mod containers;
pub mod simulator;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tenkacloud_catalog::{GitRevision, Revision, Snapshot};
use tenkacloud_cloud::{
    AmazonSettings, CloudFormationEngine, CloudHosting, CloudsEngine, CloudsParts, ConnectParts,
    Features, SimulatorSettings, SimulatorToken, TeamOf, external_id, stack_offer,
};
use tenkacloud_core::api::{ApiRequest, ApiResponse, Query};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::connections::{OtherClouds, TeamConnections};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::domain::{HostSettings, HostingDomain};
use tenkacloud_core::engine::{Probe, ProbeOptions, ProbeResult, RuntimeEngine};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::{Context, Job, SimulatorAuthority, Team};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::store::HostStore;
use tenkacloud_files::persistent_key;
use tenkacloud_https::message::Transport;
use tenkacloud_sqlite::LocalDatabase;

use clouds::{Clouds, GOOGLE};
use simulator::{ACCESS_KEY, OPERATOR, REGION, Simulator, TOKEN};

pub const START: i64 = 1_790_985_600_000;
const DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub const ENDPOINT: &str = "http://127.0.0.1:4566";

pub struct TestPlatform {
    pub now: Cell<i64>,
    pub log: RefCell<Vec<String>>,
}

impl Platform for TestPlatform {
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).unwrap();
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.now
            .set(self.now.get() + i64::try_from(milliseconds).unwrap());
        Box::pin(tokio::task::yield_now())
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

pub fn platform() -> Rc<TestPlatform> {
    Rc::new(TestPlatform {
        now: Cell::new(START),
        log: RefCell::default(),
    })
}

/// Copies a catalog's files, so that a test may change them.
pub fn copy(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

pub fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples")
}

/// The sample problems.
static CATALOG: LazyLock<(TempDir, PathBuf)> = LazyLock::new(|| {
    let owned = tempfile::tempdir().unwrap();
    let root = owned.path().join("catalog-store/snapshots").join(DIGEST);
    copy(&samples(), &root);
    // The Battle also declares disruptions that take points.
    let battle = root.join("battles/sample-server/metadata.json");
    let mut declared: Value = serde_json::from_slice(&fs::read(&battle).unwrap()).unwrap();
    let disruptions = declared["disruptions"].as_array_mut().unwrap();
    let penalty = |points| json!({ "kind": "penalty", "points": points, "durationSeconds": 150 });
    let mut costly = disruptions[0].clone();
    costly["id"] = json!("costly-outage");
    costly["effect"] = penalty(7);
    disruptions.push(costly);
    disruptions.push(json!({
        "id": "fine", "name": "減点", "eventDetailType": "FineFired",
        "description": "得点だけを減らします。", "effect": penalty(30),
        "triggers": [{ "kind": "after-deploy", "afterMinutes": 90 }],
    }));
    disruptions.push(json!({
        "id": "shrink", "name": "縮小", "eventDetailType": "ShrinkFired",
        "action": {
            "kind": "cfn-stack-update", "targetRef": "StackName",
            "paramTemplate": { "NamePrefix": "small" },
            "revert": { "afterSeconds": 60, "paramTemplate": { "NamePrefix": "large" } },
        },
    }));
    let breaker = |id: &str, fails: bool| {
        json!({
            "id": id, "name": "故障", "eventDetailType": "BreakerFired",
            "parameters": { "percent": 40 },
            "action": {
                "kind": "lambda-invoke", "targetRef": "InstanceId", "functionRef": "BreakerName",
                "paramTemplate": { "errors": "{{percent}}", "fails": fails },
                "revert": { "afterSeconds": 60, "paramTemplate": { "errors": "0" } },
            },
        })
    };
    disruptions.push(breaker("errors", false));
    disruptions.push(breaker("crash", true));
    // Its condition is met late, and no stack has what it is aimed at.
    let mut aimless = breaker("aimless", false);
    aimless["action"]["functionRef"] = json!("NoSuchOutput");
    aimless["triggers"] = json!([{ "kind": "after-deploy", "afterMinutes": 200 }]);
    disruptions.push(aimless);
    fs::write(&battle, declared.to_string()).unwrap();
    // One whose stack counts the attacks it saw by itself.
    let directory = root.join("battles/intrusion-watch");
    fs::create_dir_all(&directory).unwrap();
    declared["id"] = json!("intrusion-watch");
    declared["scoring"] = json!({
        "kind": "attack-detection", "statsOutputKey": "AttackStats", "pointsPerAttack": 5,
    });
    let members = declared.as_object_mut().unwrap();
    members.retain(|key, _| !["endpoints", "disruptions", "phases"].contains(&key.as_str()));
    fs::write(directory.join("metadata.json"), declared.to_string()).unwrap();
    let template = root.join("battles/sample-server/template.yaml");
    fs::copy(template, directory.join("template.yaml")).unwrap();
    (owned, root)
});

pub fn snapshot() -> Snapshot {
    let directory = CATALOG.1.clone();
    Snapshot {
        revision: Revision::Git(GitRevision {
            url: "https://github.com/example/catalog.git".into(),
            reference: "main".into(),
            subdir: None,
            commit: "a".repeat(40),
            digest: DIGEST.into(),
            problems_root: ".".into(),
            code: true,
        }),
        problem_root: directory.clone(),
        directory,
    }
}

pub fn metadata(problem: &str) -> Value {
    let path = CATALOG.1.join(problem).join("metadata.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

pub fn template(problem: &str) -> String {
    fs::read_to_string(CATALOG.1.join(problem).join("template.yaml")).unwrap()
}

/// What the public addresses that teams register answer.
#[derive(Default)]
pub struct Internet {
    pub answers: RefCell<BTreeMap<String, (u16, String)>>,
    pub probed: RefCell<Vec<String>>,
    /// The host has reason to ask it.
    pub open: Cell<bool>,
    /// It reaches only hosts with a name, as the shared service does.
    pub by_name_only: Cell<bool>,
}

impl Internet {
    pub fn answer(&self, url: &str, status: u16, body: &str) {
        let mut answers = self.answers.borrow_mut();
        answers.insert(url.to_owned(), (status, body.to_owned()));
    }
}

#[async_trait(?Send)]
impl Probe for Internet {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
        assert!(
            self.open.get(),
            "a Battle guest is never fetched from the host: {url}"
        );
        self.probed.borrow_mut().push(url.to_owned());
        let Some((status, body)) = self.answers.borrow().get(url).cloned() else {
            return ProbeResult::default();
        };
        ProbeResult {
            ok: options
                .expect_status
                .map_or(status == 200, |expected| expected.contains(&status)),
            status: Some(status),
            body: options.read_body.then_some(body),
            ..ProbeResult::default()
        }
    }
    fn reaches_addresses(&self) -> bool {
        !self.by_name_only.get()
    }
}

pub fn settings() -> SimulatorSettings {
    let token = SimulatorToken::Direct(TOKEN.into());
    SimulatorSettings::new(ENDPOINT, token, REGION, true).unwrap()
}

pub fn amazon() -> AmazonSettings {
    amazon_of(OPERATOR)
}

fn amazon_of(operator: &str) -> AmazonSettings {
    AmazonSettings::new(operator, REGION, ACCESS_KEY, "operator-secret").unwrap()
}

pub fn authority(id: &str, generation: i64) -> SimulatorAuthority {
    SimulatorAuthority {
        authority_id: id.into(),
        generation,
    }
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

/// The refusal an operation answered with, as `(status, kind)` and its message.
pub fn refusal<T>(result: Result<T>) -> ((u16, String), String) {
    match result {
        Err(Fault::Host(error)) => ((error.status, error.kind), error.message),
        Err(other) => panic!("expected a refusal, got {other:?}"),
        Ok(_) => panic!("expected a refusal"),
    }
}

pub fn fault<T>(result: Result<T>) -> String {
    match result {
        Err(fault) => fault.to_string(),
        Ok(_) => panic!("expected a failure"),
    }
}

struct NoPlugins;

impl PluginLoader for NoPlugins {
    fn load(&self, _definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        Err(Fault::internal("There are no plugins here."))
    }
}

/// One host process.
pub struct Stage {
    pub directory: PathBuf,
    pub platform: Rc<TestPlatform>,
    pub simulator: Rc<Simulator>,
    pub internet: Rc<Internet>,
    pub hosting: CloudHosting,
    pub engine: Rc<CloudFormationEngine>,
    /// The clouds other than AWS, on a host whose events also run there.
    pub clouds: Option<Rc<Clouds>>,
    pub others: Option<Rc<CloudsEngine>>,
    pub store: Rc<HostStore>,
    pub host: Rc<HostingDomain>,
    pub organizer: String,
    owned: Rc<TempDir>,
}

pub struct Entrant {
    pub team_id: String,
    pub key: String,
    pub session: String,
}

impl Stage {
    /// Connects before the database exists, as the first start of an installation does.
    pub async fn start(simulator: Rc<Simulator>, platform: Rc<TestPlatform>) -> Result<Self> {
        let owned = tempfile::tempdir().unwrap();
        fs::set_permissions(owned.path(), Permissions::from_mode(0o700)).unwrap();
        Self::open(simulator, platform, Rc::new(owned)).await
    }
    pub async fn plain() -> Result<Self> {
        let platform = platform();
        Self::start(Simulator::new(platform.clone()), platform).await
    }
    pub async fn battle() -> Result<Self> {
        let platform = platform();
        Self::start(Simulator::with_battle(platform.clone()), platform).await
    }
    pub async fn runtime() -> Result<Self> {
        let platform = platform();
        Self::start(Simulator::with_runtime(platform.clone()), platform).await
    }

    /// A host of competitors' accounts in AWS. Their owners created the role with the ExternalId.
    pub async fn amazon() -> Result<Self> {
        Self::amazon_of(OPERATOR).await
    }

    /// Such a host in this account.
    pub async fn amazon_of(operator: &'static str) -> Result<Self> {
        let platform = platform();
        let simulator = Simulator::amazon(platform.clone());
        simulator.operator.set(operator);
        let stage = Self::start(simulator, platform).await?;
        let external_id = stage.hosting.account_connection().external_id().to_owned();
        let role = simulator::COMPETITOR_ROLE.to_owned();
        stage.simulator.roles.borrow_mut().insert(role, external_id);
        Ok(stage)
    }

    /// Such a host whose teams also have connections of their own to other clouds.
    pub async fn everywhere() -> Result<Self> {
        let stage = Self::amazon().await?;
        let clouds = Clouds::new(Rc::clone(&stage.simulator), stage.platform.clone());
        stage.host.drain().await?;
        stage.store.close()?;
        let Self {
            simulator,
            platform,
            owned,
            ..
        } = stage;
        Self::serve(simulator, platform, owned, Some(clouds)).await
    }

    async fn open(
        simulator: Rc<Simulator>,
        platform: Rc<TestPlatform>,
        owned: Rc<TempDir>,
    ) -> Result<Self> {
        Self::serve(simulator, platform, owned, None).await
    }

    async fn serve(
        simulator: Rc<Simulator>,
        platform: Rc<TestPlatform>,
        owned: Rc<TempDir>,
        clouds: Option<Rc<Clouds>>,
    ) -> Result<Self> {
        let directory = fs::canonicalize(owned.path()).unwrap();
        let key = || external_id(&directory, &*platform);
        let parts = ConnectParts {
            external_id: &key,
            platform: platform.clone(),
            transport: Rc::clone(&simulator) as Rc<dyn Transport>,
            relays_pages: true,
            guests: simulator.guests(),
        };
        let hosting = if simulator.amazon {
            CloudHosting::amazon(&amazon_of(simulator.operator.get()), &parts)?
        } else {
            CloudHosting::connect(&settings(), &parts).await?
        };
        let master_key = persistent_key(&directory.join("host-key"), &*platform, true)?;
        let database: Rc<dyn SqlDatabase> =
            Rc::new(LocalDatabase::open(&directory.join("hosting.sqlite"))?);
        let store = Rc::new(HostStore::open(database)?);
        let teams = Rc::clone(&store);
        let team: TeamOf = Rc::new(move |job| teams.team(&job.team_id));
        let engine = hosting.engine(
            stack_offer(&[snapshot()], hosting.features())?.problems,
            Rc::clone(&team),
        );
        let engine = Rc::new(engine);
        let operator = amazon().identity(
            Rc::clone(&simulator) as Rc<dyn Transport>,
            platform.clone(),
            GOOGLE.to_owned(),
        );
        let others = clouds.as_ref().map(|clouds| -> Result<Rc<CloudsEngine>> {
            let connections =
                TeamConnections::new(Rc::clone(&store), platform.clone(), &master_key);
            let parts = CloudsParts {
                platform: platform.clone(),
                transport: Rc::clone(clouds) as Rc<dyn Transport>,
                team,
                connections: connections?,
                stacks: Some(Rc::clone(&engine) as Rc<dyn RuntimeEngine>),
                operator: Some(operator.clone()),
                organization: "acme".to_owned(),
                offered: true,
            };
            let everything = Features {
                amazon: true,
                other_clouds: true,
                ..Features::default()
            };
            let problems = stack_offer(&[clouds::snapshot()], &everything)?.problems;
            Ok(Rc::new(CloudsEngine::new(parts, problems)?))
        });
        let others = others.transpose()?;
        let runtime: Rc<dyn RuntimeEngine> = match others.clone() {
            // As the shared service has them.
            Some(others) => Rc::new(CompetitionEngine::new(CompetitionParts {
                docker: Rc::new(containers::NoContainers),
                offers_docker: false,
                cloud: Some(Rc::clone(&engine) as Rc<dyn RuntimeEngine>),
                clouds: Some(others),
                applications: None,
                battles: Vec::new(),
                plugins: Rc::new(NoPlugins),
                submissions: Vec::new(),
                warnings: Vec::new(),
                left_out: Vec::new(),
            })?),
            None => Rc::clone(&engine) as Rc<dyn RuntimeEngine>,
        };
        let internet = Rc::new(Internet::default());
        internet.open.set(simulator.amazon);
        let mut settings = HostSettings::new(master_key);
        settings.account_connection = Some(hosting.account_connection());
        settings.other_clouds = others.as_ref().map(|_| OtherClouds {
            google_identity: Some(operator.arn()),
        });
        let host = HostingDomain::new(
            Rc::clone(&store),
            runtime,
            platform.clone(),
            Rc::clone(&internet) as Rc<dyn Probe>,
            settings,
        )?;
        host.recover().await?;
        let mut fresh = [0_u8; 32];
        platform.random(&mut fresh);
        let key = store.rotate_organizer_key(fresh)?;
        let login = request("POST", "/host/login", "", Some(json!({ "key": key })));
        let session = host.admin(login).await?.body;
        let organizer = session["accessToken"].as_str().unwrap().to_owned();
        simulator.take();
        Ok(Self {
            directory,
            platform,
            simulator,
            internet,
            hosting,
            engine,
            clouds,
            others,
            store,
            host,
            organizer,
            owned,
        })
    }

    /// The same installation served by a new process.
    pub async fn restart(self) -> Result<Self> {
        self.host.drain().await?;
        self.store.close()?;
        Self::serve(self.simulator, self.platform, self.owned, self.clouds).await
    }

    pub fn advance(&self, milliseconds: i64) {
        self.platform
            .now
            .set(self.platform.now.get() + milliseconds);
    }

    pub async fn admin(&self, method: &str, path: &str, body: Value) -> Result<ApiResponse> {
        let body = (!body.is_null()).then_some(body);
        let answer = self
            .host
            .admin(request(method, path, &self.organizer, body));
        answer.await
    }
    pub async fn get(&self, team: &Entrant, path: &str) -> Result<Value> {
        let answer = self
            .host
            .participant(request("GET", path, &team.session, None));
        Ok(answer.await?.body)
    }
    pub async fn post(&self, team: &Entrant, path: &str, body: Value) -> Result<Value> {
        let answer = self
            .host
            .participant(request("POST", path, &team.session, Some(body)));
        Ok(answer.await?.body)
    }

    /// Registers and verifies the Simulator's one account.
    pub async fn account(&self) -> Result<()> {
        let accounts = "/admin/competitor-accounts";
        let account = self.simulator.account();
        let is_own = account == self.simulator.operator.get();
        let body = json!({ "awsAccountId": account, "hostingAccount": is_own });
        self.admin("POST", accounts, body).await?;
        let verify = format!("{accounts}/{account}/verify");
        self.admin("POST", &verify, Value::Null).await?;
        Ok(())
    }

    pub async fn create(
        &self,
        problems: &[&str],
        slugs: &[&str],
    ) -> Result<(String, Vec<Entrant>)> {
        let account = self.simulator.account();
        let team = |slug: &&str| {
            let mut team = json!({ "internalSlug": slug, "awsAccountId": account });
            if self.clouds.is_some() {
                team["nonAwsCredentialTeamSlug"] = json!(slug);
            }
            team
        };
        let problem = |id: &&str| json!({ "problemId": id });
        let body = json!({
            "name": "Match",
            "teams": slugs.iter().map(team).collect::<Vec<_>>(),
            "problems": problems.iter().map(problem).collect::<Vec<_>>(),
        });
        let created = self.admin("POST", "/events", body).await?.body;
        let mut entrants = Vec::new();
        for team in created["teams"].as_array().unwrap() {
            let key = team["teamLoginKey"].as_str().unwrap().to_owned();
            let exchange = request("POST", "/portal/session", &key, None);
            let session = self.host.participant(exchange).await?.body;
            entrants.push(Entrant {
                team_id: team["teamId"].as_str().unwrap().to_owned(),
                session: session["token"].as_str().unwrap().to_owned(),
                key,
            });
        }
        Ok((created["eventId"].as_str().unwrap().to_owned(), entrants))
    }

    pub async fn deploy(&self, event: &str) -> Result<()> {
        let path = format!("/events/{event}/deploy");
        assert_eq!(self.admin("POST", &path, Value::Null).await?.status, 202);
        self.host.drain().await
    }
    pub async fn retry(&self, event: &str) -> Result<()> {
        let failed = json!({ "retryFailedOnly": true });
        self.admin("POST", &format!("/events/{event}/deploy"), failed)
            .await?;
        self.host.drain().await
    }
    pub async fn begin(&self, event: &str) -> Result<()> {
        let now = json!({ "startNow": true });
        self.admin("PATCH", &format!("/events/{event}/schedule"), now)
            .await?;
        Ok(())
    }
    pub async fn remove(&self, event: &str) -> Result<()> {
        let path = format!("/events/{event}");
        assert_eq!(self.admin("DELETE", &path, Value::Null).await?.status, 202);
        self.host.drain().await
    }

    /// A deployed and started event of verified teams, with an empty request log.
    pub async fn play(&self, problems: &[&str], slugs: &[&str]) -> Result<(String, Vec<Entrant>)> {
        self.account().await?;
        let (event, teams) = self.create(problems, slugs).await?;
        self.deploy(&event).await?;
        self.begin(&event).await?;
        self.simulator.take();
        Ok((event, teams))
    }

    /// Two looks at the disruptions, as the host takes them, and what they begin.
    pub async fn disrupt(&self) -> Result<()> {
        for _ in 0..2 {
            self.host.disruption_tick()?;
            self.host.drain().await?;
        }
        Ok(())
    }

    pub fn jobs(&self, event: &str) -> Vec<Job> {
        self.store.event_jobs(event).unwrap()
    }
    /// Every job's status, in job order.
    pub fn job_states(&self, event: &str) -> Vec<&'static str> {
        let jobs = self.jobs(event).into_iter();
        jobs.map(|job| job.status.as_str()).collect()
    }
    pub fn job(&self, team: &Entrant, problem: &str) -> Job {
        let team = self.team(team);
        let id = self.store.job_id(&team.event_id, &team.team_id, problem);
        self.store.job(&id.unwrap().unwrap()).unwrap()
    }
    pub fn team(&self, team: &Entrant) -> Team {
        self.store.team(&team.team_id).unwrap()
    }
    pub fn context(&self, team: &Entrant) -> Context {
        let team = self.team(team);
        Context {
            event: self.store.event(&team.event_id).unwrap(),
            jobs: self.store.jobs_of(&team.event_id, &team.team_id).unwrap(),
            team,
            now: self.platform.now(),
        }
    }
    /// Edits a job's retained unit behind the host's back.
    pub fn edit_unit(&self, job: &Job, edit: impl FnOnce(&mut Value)) -> Job {
        let mut unit = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
        edit(&mut unit);
        let job = Job {
            unit: Some(unit.to_string()),
            ..job.clone()
        };
        self.store.put_job(&job).unwrap();
        job
    }
}

pub fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        other => panic!("expected an object, got {other}"),
    }
}

/// Runs a test on the single thread the host is written for.
pub fn run(test: impl Future<Output = Result<()>>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let result = tokio::task::LocalSet::new().block_on(&runtime.unwrap(), test);
    result.unwrap_or_else(|error| panic!("{error}"));
}
