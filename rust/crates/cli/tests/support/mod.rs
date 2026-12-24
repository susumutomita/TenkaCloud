//! A real host over real sockets and SQLite. Only the exercise runtime is a test double: each
//! environment is a small HTTP server with its own flag.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use tenkacloud_core::domain::HostingDomain;
use tenkacloud_core::engine::{
    AssertCurrent, Probe, ProbeOptions, ProbeResult, PublishedServiceId, PublishedTarget, Retain,
    RuntimeEngine, TerminalHandlers, TerminalProcess,
};
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::{Num, sha256_hex};
use tenkacloud_core::model::{Context, EngineResult, Job, Problem, ScoreEvent, Verdict};
use tenkacloud_core::platform::Platform;
use tenkacloud_core::ports::{ContainerLimits, PortRange};
use tenkacloud_core::store::HostStore;
use tenkacloud_host::http::listener::path_and_query;
use tenkacloud_host::http::transport::{Reply, Request, Server, bind, handler, json_reply, reply};
use tenkacloud_host::http::upstream::{DEADLINE, fetch, literal_address};
use tenkacloud_host::http::web::WebDirectory;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_host::server::{HostParts, LocalHost, Runtimes, ServerSettings};
use tokio::sync::Notify;
use url::Url;

pub const PROBLEM: &str = "sqli-demo";
/// Well-formed but never issued, so sign-in reaches the key check and fails there.
pub const UNKNOWN_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// The local platform with a clock the test moves.
pub struct Clock(Cell<i64>);

impl Platform for Clock {
    fn now(&self) -> i64 {
        LocalPlatform.now() + self.0.get()
    }
    fn random(&self, out: &mut [u8]) {
        LocalPlatform.random(out);
    }
    fn log(&self, _message: &str) {}
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        LocalPlatform.spawn(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        LocalPlatform.sleep(milliseconds)
    }
    fn ports_free(&self, ports: Vec<u16>, host: String) -> LocalBoxFuture<'static, bool> {
        LocalPlatform.ports_free(ports, host)
    }
}

struct Exercise {
    origin: String,
    server: Server,
}

/// Runtimes that outlive one host process, as containers do.
#[derive(Default)]
pub struct Exercises {
    running: RefCell<HashMap<String, Rc<Exercise>>>,
    paused: RefCell<HashMap<String, Rc<Exercise>>>,
    pub starts: RefCell<Vec<String>>,
    pub stops: RefCell<Vec<String>>,
    store: RefCell<Option<Rc<HostStore>>>,
    pub shells: RefCell<Vec<Rc<Shell>>>,
    /// Awaited before a shell opens.
    pub opening: RefCell<Option<Rc<Notify>>>,
    /// The service every team has published, while it is published.
    pub published: RefCell<Option<Url>>,
    pub fail_start: Cell<bool>,
    pub fail_stop: Cell<bool>,
    pub delay: Cell<Duration>,
}

/// A participant shell that echoes its input.
pub struct Shell {
    pub job: Job,
    pub writes: RefCell<Vec<String>>,
    pub resizes: RefCell<Vec<(u16, u16)>>,
    pub kills: Cell<usize>,
    handlers: Rc<dyn TerminalHandlers>,
}

#[async_trait(?Send)]
impl TerminalProcess for Shell {
    fn write(&self, data: &str) -> Result<()> {
        self.writes.borrow_mut().push(data.to_owned());
        self.handlers.on_data(data);
        Ok(())
    }
    fn kill(&self) {
        self.kills.set(self.kills.get() + 1);
    }
    async fn closed(&self) -> Result<()> {
        Ok(())
    }
    fn resizable(&self) -> bool {
        true
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.resizes.borrow_mut().push((cols, rows));
        Ok(())
    }
}

pub fn flag(job_id: &str) -> String {
    format!("TC{{{}}}", &sha256_hex(format!("flag:{job_id}"))[..20])
}

async fn exercise(mut request: Request, job_id: Rc<str>) -> Result<Reply> {
    let body = request.text(256 * 1024).await?;
    Ok(match (request.method.as_str(), request.target.as_str()) {
        ("GET", "/healthz") => json_reply(200, &json!({ "status": "ok" })),
        ("GET", "/") => {
            let html = [(hyper::header::CONTENT_TYPE, "text/html; charset=utf-8")];
            reply(200, &html, "<form action=/login method=post>")
        }
        ("POST", "/verify") => {
            let submitted: Value = serde_json::from_str(&body).unwrap_or_default();
            json_reply(
                200,
                &json!({ "correct": submitted["submission"] == flag(&job_id) }),
            )
        }
        // The training vulnerability: a quote comments the password check away.
        ("POST", "/login") if body.contains("%27+--") => {
            json_reply(200, &json!({ "flag": flag(&job_id) }))
        }
        ("POST", "/login") => json_reply(401, &json!({ "ok": false })),
        _ => json_reply(404, &json!({ "error": "not_found" })),
    })
}

impl Exercises {
    async fn pace(&self) {
        if !self.delay.get().is_zero() {
            tokio::time::sleep(self.delay.get()).await;
        }
    }
    fn find(&self, job: &Job) -> Result<Rc<Exercise>> {
        let running = self.running.borrow();
        let found = running.get(&job.job_id).map(Rc::clone);
        found.ok_or_else(|| Fault::internal("Fixture runtime is not running."))
    }
    /// The environment disappears behind the host's back.
    pub async fn lose(&self, job_id: &str) {
        let exercise = self.running.borrow_mut().remove(job_id);
        if let Some(exercise) = exercise {
            exercise.server.close().await;
        }
    }
    fn result(
        context: &Context,
        solved: bool,
        kind: &str,
        entry: Option<(&str, f64)>,
    ) -> EngineResult {
        let mut events = context.team.score_events.clone();
        let mut score = context.team.score;
        if let Some((source, points)) = entry {
            let job = context
                .job(PROBLEM)
                .map(|job| job.job_id.clone())
                .unwrap_or_default();
            let at = tenkacloud_core::js::iso(context.now);
            let entry = ScoreEvent::new(&job, PROBLEM, source, points, at);
            let verdict = if kind == "wrong" {
                Verdict::Wrong
            } else {
                Verdict::Ok
            };
            events.insert(0, entry.with_result(verdict));
            score = Num(score.0 + points);
        }
        let mut body = Map::new();
        body.insert("kind".into(), kind.into());
        body.insert("totalScore".into(), score.into());
        EngineResult {
            status: 200,
            body,
            snapshot: Some(json!({ "solved": solved }).to_string()),
            score,
            completed_problems: i64::from(solved),
            score_events: events,
        }
    }
}

pub struct ExerciseEngine(pub Rc<Exercises>);

#[async_trait(?Send)]
impl RuntimeEngine for ExerciseEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        let problem = json!({
            "problemId": PROBLEM,
            "name": "SQL injection exercise fixture",
            "definition": json!({ "fixture": "private-fixture-descriptor" }).to_string(),
        });
        Rc::new(vec![
            serde_json::from_value(problem).unwrap_or_else(|error| panic!("{error}")),
        ])
    }
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        retain(Some(json!({ "jobId": job.job_id }).to_string()))?;
        if self.0.fail_start.get() {
            return Err(Fault::internal(
                "Injected runtime failure; retain ownership.",
            ));
        }
        self.0.pace().await;
        self.0.starts.borrow_mut().push(job.job_id.clone());
        let listener = bind("127.0.0.1", 0).await;
        let (listener, address) = listener.map_err(|error| Fault::internal(error.to_string()))?;
        let id: Rc<str> = job.job_id.as_str().into();
        let server = Server::start(
            listener,
            handler(move |request| exercise(request, Rc::clone(&id))),
        );
        let exercise = Rc::new(Exercise {
            origin: format!("http://{address}"),
            server,
        });
        self.0
            .running
            .borrow_mut()
            .insert(job.job_id.clone(), exercise);
        Ok(())
    }
    async fn recover(&self, job: &Job) -> Result<()> {
        self.0.find(job).map(drop)
    }
    async fn stop(&self, job: &Job) -> Result<()> {
        if self.0.fail_stop.get() {
            return Err(Fault::internal("Injected cleanup failure."));
        }
        self.0.pace().await;
        self.0.stops.borrow_mut().push(job.job_id.clone());
        self.0.lose(&job.job_id).await;
        let paused = self.0.paused.borrow_mut().remove(&job.job_id);
        if let Some(paused) = paused {
            paused.server.close().await;
        }
        Ok(())
    }
    async fn pause(&self, job: &Job) -> Result<()> {
        self.0.pace().await;
        let exercise = self.0.find(job)?;
        self.0.running.borrow_mut().remove(&job.job_id);
        self.0
            .paused
            .borrow_mut()
            .insert(job.job_id.clone(), exercise);
        Ok(())
    }
    async fn resume(&self, job: &Job) -> Result<()> {
        let paused = self.0.paused.borrow_mut().remove(&job.job_id);
        if let Some(paused) = paused {
            self.0
                .running
                .borrow_mut()
                .insert(job.job_id.clone(), paused);
        }
        self.0.find(job).map(drop)
    }
    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        let problem = json!({
            "problemId": PROBLEM,
            "name": "SQL injection exercise fixture",
            "instructions": "Find the admin flag.",
            "writeup": "private-solution",
            "score": context.team.score,
        });
        let mut view = Map::new();
        view.insert("problems".into(), json!([problem]));
        Ok(view)
    }
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        let solved = context
            .team
            .snapshot
            .as_deref()
            .unwrap_or("")
            .contains("true");
        if solved {
            return Ok(Exercises::result(context, true, "already_scored", None));
        }
        let Some(job) = context.job(PROBLEM) else {
            return Err(refuse(404, "Unknown problem."));
        };
        let surface = self.surface(job)?;
        let submitted = json!({ "submission": body["flag"] }).to_string();
        let verdict = call(&surface, "POST", "/verify", &[], submitted).await?;
        Ok(if verdict.json()["correct"] == true {
            Exercises::result(context, true, "ok", Some(("flag", 100.0)))
        } else {
            Exercises::result(context, false, "wrong", Some(("flag-wrong", -5.0)))
        })
    }
    async fn hint(&self, _: &Context, _: &str, _: &str) -> Result<EngineResult> {
        Err(refuse(404, "Unknown hint."))
    }
    fn terminal_supported(&self, _job: &Job) -> Result<bool> {
        Ok(true)
    }
    async fn open_terminal(
        &self,
        job: &Job,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let opening = self.0.opening.borrow().clone();
        if let Some(opening) = opening {
            opening.notified().await;
        }
        assert_current()?;
        let shell = Rc::new(Shell {
            job: job.clone(),
            writes: RefCell::default(),
            resizes: RefCell::default(),
            kills: Cell::new(0),
            handlers,
        });
        self.0.shells.borrow_mut().push(Rc::clone(&shell));
        Ok(shell)
    }
    fn network_supported(&self, _job: &Job) -> Result<bool> {
        Ok(true)
    }
    async fn network_view(&self, _context: &Context, _problem_id: &str) -> Result<Value> {
        Ok(json!({ "supported": true, "declared": [], "shared": [] }))
    }
    fn supports_published_web(&self) -> bool {
        true
    }
    async fn published_web_target(
        &self,
        context: &Context,
        _own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<PublishedTarget> {
        let published = self.0.published.borrow().clone();
        let (Some(url), "web") = (published, target.service_id.as_str()) else {
            return Err(refuse(404, "Not published"));
        };
        let address = literal_address(&url)?;
        let store = self.0.store.borrow().clone();
        let store = store.ok_or_else(|| Fault::internal("no store"))?;
        let jobs = store.jobs_of(&context.event.event_id, &target.team_id)?;
        let job = jobs
            .into_iter()
            .next()
            .ok_or_else(|| refuse(404, "Not published"))?;
        Ok(PublishedTarget {
            job,
            address: address.ip().to_string(),
            port: address.port(),
        })
    }
    fn surface(&self, job: &Job) -> Result<String> {
        self.0.find(job).map(|exercise| exercise.origin.clone())
    }
}

struct NoProbe;

#[async_trait(?Send)]
impl Probe for NoProbe {
    async fn probe(&self, _url: &str, _options: ProbeOptions) -> ProbeResult {
        ProbeResult::default()
    }
}

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
    }
}

/// One request on its own connection. `headers` may replace the Host this sends by default.
pub async fn call(
    origin: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: impl Into<Vec<u8>>,
) -> Result<Answer> {
    let parse = |error: &dyn std::fmt::Display| Fault::internal(error.to_string());
    let origin = Url::parse(origin).map_err(|error| parse(&error))?;
    let url = origin.join(path).map_err(|error| parse(&error))?;
    let host = tenkacloud_host::http::listener::authority(&origin);
    let mut sent = HeaderMap::new();
    for (name, value) in [("host", host.as_str())].iter().chain(headers) {
        let name = HeaderName::try_from(*name).map_err(|error| parse(&error))?;
        sent.insert(
            name,
            HeaderValue::from_str(value).map_err(|error| parse(&error))?,
        );
    }
    let method = method.parse().map_err(|error| parse(&error))?;
    let target = path_and_query(&url)?;
    let answer = fetch(
        literal_address(&origin)?,
        method,
        target,
        sent,
        Some(body.into()),
        DEADLINE,
    )
    .await?;
    Ok(Answer {
        status: answer.status,
        headers: answer.headers,
        body: answer.body.to_vec(),
    })
}

pub struct Fixture {
    directory: tempfile::TempDir,
    customize: fn(&mut ServerSettings),
    pub exercises: Rc<Exercises>,
    pub clock: Rc<Clock>,
    pub gateway_ports: PortRange,
    pub host: Rc<LocalHost>,
    pub organizer_key: String,
    pub session: Value,
}

#[derive(Clone)]
pub struct Team {
    pub id: String,
    pub key: String,
}

pub struct Event {
    pub id: String,
    pub teams: Vec<Team>,
}

/// An exercise opened the way a participant's browser does it.
pub struct Opened {
    pub link: String,
    pub origin: String,
    pub cookie: String,
    pub flag: String,
}

/// A range no other test of this process uses, from a random start so that a gateway left by an
/// earlier run is unlikely to matter. Below 32768, where Linux starts handing out ports for
/// outgoing connections.
pub fn gateway_ports() -> PortRange {
    static FIRST: OnceLock<u16> = OnceLock::new();
    static TAKEN: AtomicU16 = AtomicU16::new(0);
    let first = FIRST.get_or_init(|| {
        let mut random = [0; 2];
        LocalPlatform.random(&mut random);
        u16::from_le_bytes(random) % 250
    });
    let start = 20_000 + (first + TAKEN.fetch_add(1, Ordering::Relaxed)) % 250 * 50;
    PortRange {
        start,
        end: start + 39,
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or("").to_owned()
}

impl Fixture {
    pub async fn new(customize: fn(&mut ServerSettings)) -> Result<Self> {
        let directory = tempfile::tempdir().map_err(|error| Fault::internal(error.to_string()))?;
        for application in ["application-admin-console", "participant-portal"] {
            let web = directory
                .path()
                .join("web")
                .join(application)
                .join("assets");
            let page = web.join("../host.html");
            std::fs::create_dir_all(&web)
                .and_then(|()| std::fs::write(page, "<!doctype html><title>Fixture</title>"))
                .and_then(|()| std::fs::write(web.join("app.js"), "export {}"))
                .map_err(|error| Fault::internal(error.to_string()))?;
        }
        let exercises = Rc::<Exercises>::default();
        let clock = Rc::new(Clock(Cell::new(0)));
        let gateway_ports = gateway_ports();
        let host = Self::open(&directory, &exercises, &clock, gateway_ports, customize).await?;
        let organizer_key = host.organizer_key.clone().unwrap_or_default();
        let mut fixture = Self {
            directory,
            customize,
            exercises,
            clock,
            gateway_ports,
            host,
            organizer_key,
            session: Value::Null,
        };
        fixture.login().await?;
        Ok(fixture)
    }

    async fn open(
        directory: &tempfile::TempDir,
        exercises: &Rc<Exercises>,
        clock: &Rc<Clock>,
        gateway_ports: PortRange,
        customize: fn(&mut ServerSettings),
    ) -> Result<Rc<LocalHost>> {
        let mut settings = ServerSettings {
            data_directory: directory.path().join("data"),
            hostname: "127.0.0.1".into(),
            admin_port: 0,
            participant_port: 0,
            gateway_ports,
            public: None,
            console_appliance: None,
            container_limits: ContainerLimits::default(),
            vpn: None,
        };
        customize(&mut settings);
        let files = WebDirectory::open(&directory.path().join("web"))
            .map_err(|error| Fault::internal(error.to_string()))?;
        let parts = HostParts {
            files: Rc::new(files),
            platform: Rc::clone(clock) as _,
        };
        let engine = Rc::new(ExerciseEngine(Rc::clone(exercises)));
        let exercises = Rc::clone(exercises);
        let started = LocalHost::start(settings, parts, move |_, store| {
            *exercises.store.borrow_mut() = Some(Rc::clone(store));
            Ok(Runtimes {
                engine,
                account_connection: None,
                public_probe: Rc::new(NoProbe),
            })
        });
        started.await.map(Rc::new)
    }

    pub async fn restart(&mut self) -> Result<()> {
        self.host.stop(false).await?;
        self.host = Self::open(
            &self.directory,
            &self.exercises,
            &self.clock,
            self.gateway_ports,
            self.customize,
        )
        .await?;
        Ok(())
    }

    pub fn data(&self) -> PathBuf {
        self.directory.path().join("data")
    }
    pub fn domain(&self) -> Rc<HostingDomain> {
        self.host
            .domain()
            .unwrap_or_else(|| panic!("the host is running"))
    }
    pub fn store(&self) -> Rc<HostStore> {
        Rc::clone(&self.domain().store)
    }
    pub fn advance(&self, milliseconds: i64) {
        self.clock.0.set(self.clock.0.get() + milliseconds);
    }
    pub async fn drain(&self) -> Result<()> {
        self.domain().drain().await
    }

    pub async fn login(&mut self) -> Result<()> {
        let body = json!({ "key": self.organizer_key }).to_string();
        let headers = [("content-type", "application/json")];
        let login = call(
            &self.host.admin_origin,
            "POST",
            "/api/host/login",
            &headers,
            body,
        )
        .await?;
        assert_eq!(login.status, 200, "{}", login.text());
        self.session = login.json();
        Ok(())
    }

    /// An organizer request with this fixture's session.
    pub async fn admin(&self, method: &str, path: &str, body: Value) -> Result<Answer> {
        self.bearer(
            &self.host.admin_origin,
            method,
            path,
            &text(&self.session["idToken"]),
            body,
        )
        .await
    }

    pub async fn bearer(
        &self,
        origin: &str,
        method: &str,
        path: &str,
        token: &str,
        body: Value,
    ) -> Result<Answer> {
        // Behind a proxy the origin is public and the listener is not.
        let ports = &self.domain().settings.listener_ports;
        let listener = format!("http://127.0.0.1:{}", ports[1]);
        let host = origin.trim_start_matches("https://").to_owned();
        let bearer = format!("Bearer {token}");
        let mut headers = Vec::new();
        let origin = if origin.starts_with("https:") {
            headers.push(("host", host.as_str()));
            listener.as_str()
        } else {
            origin
        };
        if !token.is_empty() {
            headers.push(("authorization", bearer.as_str()));
        }
        if body.is_null() {
            return call(origin, method, path, &headers, "").await;
        }
        headers.push(("content-type", "application/json"));
        call(origin, method, path, &headers, body.to_string()).await
    }

    pub async fn sign_in(&self, key: &str) -> Result<String> {
        let origin = &self.host.participant_origin;
        let session = self
            .bearer(origin, "POST", "/api/portal/session", key, Value::Null)
            .await?;
        Ok(text(&session.json()["token"]))
    }

    /// A participant request; signs the team in first, as its browser does.
    pub async fn play(&self, team: &Team, method: &str, path: &str, body: Value) -> Result<Answer> {
        let token = self.sign_in(&team.key).await?;
        self.bearer(&self.host.participant_origin, method, path, &token, body)
            .await
    }

    pub async fn submit(&self, team: &Team, flag: &str) -> Result<Answer> {
        let body = json!({ "problemId": PROBLEM, "flag": flag });
        self.play(team, "POST", "/api/portal/me/submit-flag", body)
            .await
    }

    pub async fn create(&self) -> Result<Event> {
        let created = self
            .admin(
                "POST",
                "/api/events",
                json!({
                    "name": "Two-team event",
                    "teams": [{ "internalSlug": "team-a" }, { "internalSlug": "team-b" }],
                    "problems": [{ "problemId": PROBLEM, "defaultRegion": "local" }],
                }),
            )
            .await?;
        assert_eq!(created.status, 201, "{}", created.text());
        let created = created.json();
        let teams = created["teams"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|team| Team {
                id: text(&team["teamId"]),
                key: text(&team["teamLoginKey"]),
            });
        Ok(Event {
            id: text(&created["eventId"]),
            teams: teams.collect(),
        })
    }

    pub async fn deploy(&self, event: &Event) -> Result<()> {
        let path = format!("/api/events/{}/deploy", event.id);
        assert_eq!(self.admin("POST", &path, json!({})).await?.status, 202);
        self.drain().await
    }

    pub async fn begin(&self, event: &Event) -> Result<()> {
        let path = format!("/api/events/{}/schedule", event.id);
        let answer = self
            .admin("PATCH", &path, json!({ "startNow": true }))
            .await?;
        assert_eq!(answer.status, 200, "{}", answer.text());
        Ok(())
    }

    /// Created, deployed and started.
    pub async fn event(&self) -> Result<Event> {
        let event = self.create().await?;
        self.deploy(&event).await?;
        self.begin(&event).await?;
        Ok(event)
    }

    pub fn job(&self, event: &Event, team: &Team) -> Result<Job> {
        let jobs = self.store().jobs_of(&event.id, &team.id)?;
        jobs.into_iter()
            .next()
            .ok_or_else(|| Fault::internal("no job"))
    }

    pub async fn link(&self, team: &Team) -> Result<String> {
        let view = self
            .play(team, "GET", "/api/portal/me", Value::Null)
            .await?;
        assert_eq!(view.status, 200, "{}", view.text());
        Ok(text(&view.json()["problems"][0]["stackOutputs"]["Web"]))
    }

    pub async fn open_exercise(&self, team: &Team) -> Result<Opened> {
        let link = self.link(team).await?;
        let origin =
            Url::parse(&link).map_err(|error| Fault::internal(format!("{link}: {error}")))?;
        let origin = origin.origin().ascii_serialization();
        let handoff = call(&origin, "GET", &link, &[], "").await?;
        assert_eq!(handoff.status, 303, "{}", handoff.text());
        let cookie = handoff
            .header("set-cookie")
            .split(';')
            .next()
            .unwrap_or("")
            .to_owned();
        let headers = [
            ("content-type", "application/x-www-form-urlencoded"),
            ("cookie", cookie.as_str()),
            ("origin", origin.as_str()),
        ];
        let attacked = call(&origin, "POST", "/login", &headers, "username=admin%27+--").await?;
        assert_eq!(attacked.status, 200, "{}", attacked.text());
        let flag = text(&attacked.json()["flag"]);
        Ok(Opened {
            link,
            origin,
            cookie,
            flag,
        })
    }

    pub async fn close(self) -> Result<()> {
        self.host.stop(false).await?;
        let mut all: Vec<_> = self.exercises.running.borrow_mut().drain().collect();
        all.extend(self.exercises.paused.borrow_mut().drain());
        for (_, exercise) in all {
            exercise.server.close().await;
        }
        Ok(())
    }
}

/// Runs a test on the single thread the host is written for.
pub fn run(test: impl AsyncFnOnce(&mut Fixture) -> Result<()>) {
    run_with(|_| {}, test);
}

pub fn run_with(
    customize: fn(&mut ServerSettings),
    test: impl AsyncFnOnce(&mut Fixture) -> Result<()>,
) {
    block_on(async {
        let mut fixture = Fixture::new(customize).await?;
        test(&mut fixture).await?;
        fixture.close().await
    });
}

pub fn block_on(test: impl Future<Output = Result<()>>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = runtime.unwrap_or_else(|error| panic!("{error}"));
    let result = tokio::task::LocalSet::new().block_on(&runtime, test);
    result.unwrap_or_else(|error| panic!("{error}"));
}

/// Waits for something another task does.
pub async fn until(condition: impl Fn() -> bool) {
    let settled = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let settled = tokio::time::timeout(Duration::from_secs(5), settled).await;
    assert!(
        settled.is_ok(),
        "The expected state was not reached in time."
    );
}
