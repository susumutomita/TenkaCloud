//! Holds a small competition on a built executable, as an organizer and two teams would:
//! create, deploy, start, solve, score, stop, restart, tear down, clear.
//!
//!     cargo run --example acceptance -- <tenkacloud> [--simulator <executable> | --managed-simulator] [--docker]
//!
//! The Battle is always played. `--simulator` adds Hello World on that Simulator,
//! `--managed-simulator` on the release that the executable downloads, and `--docker` adds an
//! exercise on this machine's Docker.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions, Permissions};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use serde_json::{Value, json};
use tenkacloud_cloud::{Credentials, sign};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::Request;
use url::Url;

const BATTLE: &str = "crypto-battle";
const HELLO: &str = "hello-world";
const DOCKER: &str = "sqli-demo";
/// Runs the rest of the arguments with standard input as the controlling terminal.
const IN_TERMINAL: &str = "--in-terminal";
const ACCOUNT: &str = "000000000000";
const PATIENCE: Duration = Duration::from_secs(180);

fn io(error: impl std::fmt::Display) -> Fault {
    Fault::internal(error.to_string())
}

/// What to run, and where its state goes.
struct Setup {
    binary: PathBuf,
    home: tempfile::TempDir,
    simulator: Vec<String>,
    docker: bool,
}

impl Setup {
    fn parse() -> Result<Self> {
        let mut arguments = std::env::args().skip(1);
        let Some(binary) = arguments.next() else {
            fail!("Name the tenkacloud executable to test.")
        };
        let mut simulator = vec!["--no-simulator".to_owned()];
        let mut docker = false;
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--simulator" => {
                    let Some(path) = arguments.next() else {
                        fail!("--simulator needs an executable.")
                    };
                    simulator = vec!["--simulator-binary".to_owned(), path];
                }
                "--managed-simulator" => simulator.clear(),
                "--docker" => docker = true,
                _ => fail!("Unknown option {argument}."),
            }
        }
        let private = Permissions::from_mode(0o700);
        let home = tempfile::Builder::new().permissions(private).tempdir();
        Ok(Self {
            binary: std::path::absolute(binary).map_err(io)?,
            home: home.map_err(io)?,
            simulator,
            docker,
        })
    }

    fn has_simulator(&self) -> bool {
        self.simulator
            .first()
            .is_none_or(|option| option != "--no-simulator")
    }

    /// Nothing of the caller's environment but how to find programs and leave the network.
    fn command(&self, program: &OsStr) -> Command {
        let mut command = Command::new(program);
        command.env_clear().current_dir(self.home.path());
        command.env("HOME", self.home.path());
        for name in [
            "PATH",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    fn run(&self, arguments: &[&str]) -> Result<String> {
        let output = self
            .command(self.binary.as_os_str())
            .args(arguments)
            .output();
        let output = output.map_err(io)?;
        let text = String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
        if !output.status.success() {
            fail!("tenkacloud {} failed: {text}", arguments.join(" "));
        }
        Ok(text)
    }
}

/// A host in a terminal of its own, because the organizer's key goes nowhere else.
struct Host {
    process: Child,
    terminal: Arc<Mutex<String>>,
    admin: String,
    participant: String,
    organizer: String,
}

impl Host {
    async fn start(setup: &Setup) -> Result<Self> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).map_err(io)?;
        grantpt(&master).map_err(io)?;
        unlockpt(&master).map_err(io)?;
        let name = ptsname(&master, Vec::new()).map_err(io)?;
        let mut slave = OpenOptions::new();
        let slave = slave.read(true).write(true);
        let slave = slave.open(OsStr::from_bytes(name.to_bytes())).map_err(io)?;
        let stdio = || slave.try_clone().map(Stdio::from).map_err(io);
        let process = setup
            .command(std::env::current_exe().map_err(io)?.as_os_str())
            .arg(IN_TERMINAL)
            .arg(&setup.binary)
            .arg("start")
            .args(&setup.simulator)
            .stdin(stdio()?)
            .stdout(stdio()?)
            .stderr(stdio()?)
            .spawn()
            .map_err(io)?;
        let terminal = Arc::<Mutex<String>>::default();
        let seen = Arc::clone(&terminal);
        std::thread::spawn(move || {
            let mut master = File::from(master);
            let mut buffer = [0; 4096];
            // Linux ends a closed terminal with an error.
            while let Ok(read @ 1..) = master.read(&mut buffer) {
                if let Ok(mut seen) = seen.lock() {
                    seen.push_str(&String::from_utf8_lossy(&buffer[..read]));
                }
            }
        });
        let mut host = Self {
            process,
            terminal,
            admin: String::new(),
            participant: String::new(),
            organizer: String::new(),
        };
        let began = Instant::now();
        while !host.shown().contains("Ctrl+C or tenkacloud down") {
            let ended = host.process.try_wait().map_err(io)?.is_some();
            if ended || began.elapsed() > PATIENCE {
                fail!("The host did not start:\n{}", host.shown());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        host.admin = host.after("Host console: ")?;
        host.participant = host.after("Participant portal: ")?;
        let key = host.after("Organizer key (shown once): ")?;
        let session = send(
            &host.admin,
            "",
            "POST",
            "/api/host/login",
            json!({ "key": key }),
        )
        .await?;
        host.organizer = field(&session, "/idToken")?;
        println!("host ready after {:.1} s", began.elapsed().as_secs_f64());
        Ok(host)
    }

    fn shown(&self) -> String {
        self.terminal
            .lock()
            .map(|text| text.clone())
            .unwrap_or_default()
    }

    fn after(&self, label: &str) -> Result<String> {
        let shown = self.shown();
        let rest = shown.split_once(label).map(|(_, rest)| rest);
        match rest.and_then(|rest| rest.split_whitespace().next()) {
            Some(word) => Ok(word.to_owned()),
            None => fail!("The host did not show {label:?}."),
        }
    }

    async fn organize(&self, method: &'static str, path: &str, body: Value) -> Result<Value> {
        send(&self.admin, &self.organizer, method, path, body).await
    }

    /// Another terminal's `tenkacloud down` ends this one.
    fn stop(mut self, setup: &Setup) -> Result<()> {
        setup.run(&["down"])?;
        let status = self.process.wait().map_err(io)?;
        if !status.success() {
            fail!("The host ended with {status}:\n{}", self.shown());
        }
        Ok(())
    }
}

/// The JSON answer to one request; `null` as `body` sends none.
async fn exchange(
    origin: &str,
    token: &str,
    method: &'static str,
    path: &str,
    body: Value,
) -> Result<(u16, Value)> {
    let url = Url::parse(origin)
        .and_then(|origin| origin.join(path))
        .map_err(io)?;
    let mut request = Request::post(
        url,
        if body.is_null() {
            String::new()
        } else {
            body.to_string()
        },
    );
    request.method = method;
    let mut request = request.header("content-type", "application/json");
    if !token.is_empty() {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    receive(request).await
}

async fn receive(request: Request) -> Result<(u16, Value)> {
    let address = request.url.socket_addrs(|| None).map_err(io)?;
    let Some(address) = address.first() else {
        fail!("{} has no address.", request.url)
    };
    let response = DirectTransport::new().send_to(*address, request).await?;
    let status = response.status;
    let body = response.read(8 << 20).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn send(
    origin: &str,
    token: &str,
    method: &'static str,
    path: &str,
    body: Value,
) -> Result<Value> {
    let (status, answer) = exchange(origin, token, method, path, body).await?;
    if status >= 300 {
        fail!("{method} {path} answered {status}: {answer}");
    }
    Ok(answer)
}

fn field(value: &Value, pointer: &str) -> Result<String> {
    match value.pointer(pointer).and_then(Value::as_str) {
        Some(text) => Ok(text.to_owned()),
        None => fail!("{pointer} is missing in {value}"),
    }
}

fn expect(what: &str, actual: &Value, expected: &Value) -> Result<()> {
    if actual != expected {
        fail!("{what}: expected {expected}, got {actual}");
    }
    println!("  {what}: {actual}");
    Ok(())
}

/// An event with one problem and the teams `alpha` and `beta`.
struct Event {
    problem: &'static str,
    path: String,
    teams: [String; 2],
}

impl Event {
    async fn create(host: &Host, problem: &'static str) -> Result<Self> {
        println!("{problem}");
        let account = if problem == HELLO {
            json!(ACCOUNT)
        } else {
            Value::Null
        };
        let mut teams = [
            json!({ "internalSlug": "alpha" }),
            json!({ "internalSlug": "beta" }),
        ];
        if !account.is_null() {
            // The Simulator has one account, so one team uses it.
            teams[0]["awsAccountId"] = account;
        }
        let teams = if problem == HELLO {
            &teams[..1]
        } else {
            &teams[..]
        };
        let request =
            json!({ "name": problem, "teams": teams, "problems": [{ "problemId": problem }] });
        let event = host.organize("POST", "/api/events", request).await?;
        let path = format!("/api/events/{}", field(&event, "/eventId")?);
        let mut keys = [String::new(), String::new()];
        for (index, key) in keys.iter_mut().enumerate().take(teams.len()) {
            let login = field(&event, &format!("/teams/{index}/teamLoginKey"))?;
            let play = &host.participant;
            let session = send(play, &login, "POST", "/api/portal/session", Value::Null).await?;
            *key = field(&session, "/token")?;
        }
        host.organize("POST", &format!("{path}/deploy"), json!({}))
            .await?;
        let event = Self {
            problem,
            path,
            teams: keys,
        };
        if problem == DOCKER {
            // Participants start their own containers.
        } else {
            event.wait(host, "COMPLETE").await?;
        }
        let schedule = format!("{}/schedule", event.path);
        host.organize("PATCH", &schedule, json!({ "startNow": true }))
            .await?;
        Ok(event)
    }

    async fn jobs(&self, host: &Host) -> Result<Vec<Value>> {
        let event = host.organize("GET", &self.path, Value::Null).await?;
        let jobs = &event["deploymentsByProblem"][self.problem];
        Ok(jobs.as_array().cloned().unwrap_or_default())
    }

    async fn wait(&self, host: &Host, status: &str) -> Result<()> {
        let began = Instant::now();
        loop {
            let jobs = self.jobs(host).await?;
            if !jobs.is_empty() && jobs.iter().all(|job| job["status"] == status) {
                println!("  {status} after {:.1} s", began.elapsed().as_secs_f64());
                return Ok(());
            }
            if began.elapsed() > PATIENCE || jobs.iter().any(|job| job["status"] == "FAILED") {
                fail!("{} did not reach {status}: {jobs:?}", self.problem);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn play(&self, host: &Host, team: usize, path: &str, body: Value) -> Result<Value> {
        let method = if body.is_null() { "GET" } else { "POST" };
        let path = format!("/api/portal{path}");
        send(&host.participant, &self.teams[team], method, &path, body).await
    }

    async fn problem(&self, host: &Host, team: usize) -> Result<Value> {
        let mut me = self.play(host, team, "/me", Value::Null).await?;
        let mut problems = me["problems"].as_array_mut().into_iter().flatten();
        match problems.find(|problem| problem["problemId"] == self.problem) {
            Some(problem) => Ok(problem.take()),
            None => fail!("{} is not shown to its team.", self.problem),
        }
    }

    async fn submit(&self, host: &Host, team: usize, flag: &str) -> Result<Value> {
        let body = json!({ "problemId": self.problem, "flag": flag });
        self.play(host, team, "/me/submit-flag", body).await
    }

    async fn tear_down(&self, host: &Host) -> Result<()> {
        host.organize("DELETE", &self.path, Value::Null).await?;
        self.wait(host, "DELETED").await
    }
}

async fn battle(host: &Host) -> Result<Event> {
    let event = Event::create(host, BATTLE).await?;
    let ready = json!({ "op": { "kind": "ready" } });
    for team in 0..2 {
        event
            .play(host, team, "/me/coordination/op", ready.clone())
            .await?;
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let view = event
        .play(host, 0, "/me/coordination/projection", Value::Null)
        .await?;
    let orders = view
        .pointer("/projection/myContracts")
        .and_then(Value::as_array);
    let leak = orders.into_iter().flatten().find(|order| {
        let methods = order["allowedMethods"].as_array();
        methods.is_some_and(|methods| methods.iter().any(|method| method == "leak"))
    });
    let Some(order) = leak else {
        fail!("No order can be leaked: {view}")
    };
    let leak = json!({ "op": { "kind": "leak", "contractId": order["id"] } });
    event
        .play(host, 0, "/me/coordination/op", leak.clone())
        .await?;
    let path = "/api/portal/me/coordination/op";
    let (status, _) = exchange(&host.participant, &event.teams[0], "POST", path, leak).await?;
    expect(
        "a repeated move is refused with",
        &json!(status),
        &json!(422),
    )?;
    let scores = [event.problem(host, 0).await?, event.problem(host, 1).await?];
    let scores = json!([scores[0]["score"], scores[1]["score"]]);
    expect("scores", &scores, &json!([10, 0]))?;
    Ok(event)
}

/// Reads one parameter of the exercise with the team's own temporary credentials.
async fn parameter(host: &Host, event: &Event, name: &str) -> Result<(u16, Value)> {
    let jobs = event.jobs(host).await?;
    let job = field(&json!(jobs), "/0/jobId")?;
    let path = format!("/me/cli-credentials?jobId={job}");
    let issued = event.play(host, 0, &path, Value::Null).await?;
    let issued = &issued["credentials"];
    let credentials = Credentials {
        access_key_id: field(issued, "/accessKeyId")?,
        secret_access_key: field(issued, "/secretAccessKey")?,
        session_token: Some(field(issued, "/sessionToken")?),
        expiration: None,
    };
    let url = Url::parse(&field(issued, "/endpointUrl")?).map_err(io)?;
    let request = Request::post(url, json!({ "Name": name }).to_string())
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "AmazonSSM.GetParameter");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io)?;
    let region = field(issued, "/region")?;
    let now = i64::try_from(now.as_millis()).map_err(io)?;
    receive(sign(request, &credentials, &region, "ssm", now)?).await
}

async fn hello(host: &Host) -> Result<Event> {
    let accounts = "/api/admin/competitor-accounts";
    let account = json!({
        "awsAccountId": ACCOUNT, "competitorRoleName": "TenkaCloud-SimulatorDeploy-Role",
    });
    host.organize("POST", accounts, account).await?;
    host.organize("POST", &format!("{accounts}/{ACCOUNT}/verify"), Value::Null)
        .await?;
    let event = Event::create(host, HELLO).await?;
    let problem = event.problem(host, 0).await?;
    let name = field(&problem, "/stackOutputs/ParameterName")?;
    let (status, answer) = parameter(host, &event, &name).await?;
    expect(
        "the team reads its parameter with",
        &json!(status),
        &json!(200),
    )?;
    let (status, _) = parameter(host, &event, "/outside/hello").await?;
    expect(
        "another parameter is refused with",
        &json!(status),
        &json!(400),
    )
    .or_else(|_| {
        expect(
            "another parameter is refused with",
            &json!(status),
            &json!(403),
        )
    })?;
    event.submit(host, 0, "TC{wrong}").await?;
    let solved = event
        .submit(host, 0, &field(&answer, "/Parameter/Value")?)
        .await?;
    expect("the answer is", &solved["kind"], &json!("ok"))?;
    Ok(event)
}

/// Follows the access link and logs in the way the exercise teaches.
async fn injected_flag(link: &str) -> Result<String> {
    let link = Url::parse(link).map_err(io)?;
    let address = link.socket_addrs(|| None).map_err(io)?[0];
    let entered = DirectTransport::new()
        .send_to(address, Request::get(link.clone()))
        .await?;
    let cookie = entered
        .header_value("set-cookie")
        .unwrap_or_default()
        .to_owned();
    let cookie = cookie.split(';').next().unwrap_or_default();
    let origin = link.origin().ascii_serialization();
    let login = link.join("/login").map_err(io)?;
    let request = Request::post(login, "username=admin%27+--&password=x")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("origin", origin)
        .header("cookie", cookie);
    let (status, answer) = receive(request).await?;
    if status != 200 {
        fail!("The exercise answered {status}: {answer}");
    }
    field(&answer, "/flag")
}

async fn docker(host: &Host) -> Result<Event> {
    let event = Event::create(host, DOCKER).await?;
    let flags = [
        running(host, &event, 0).await?,
        running(host, &event, 1).await?,
    ];
    if flags[0] == flags[1] {
        fail!("Both teams have the same flag.");
    }
    let foreign = event.submit(host, 0, &flags[1]).await?;
    expect(
        "the other team's flag is",
        &foreign["kind"],
        &json!("wrong"),
    )?;
    let own = event.submit(host, 0, &flags[0]).await?;
    expect("the team's own flag is", &own["kind"], &json!("ok"))?;
    Ok(event)
}

/// Starts the team's containers unless they run, and solves the exercise in them.
async fn running(host: &Host, event: &Event, team: usize) -> Result<String> {
    let began = Instant::now();
    let path = format!("/me/problems/{DOCKER}/container/start");
    if event.problem(host, team).await?["stackOutputs"]["Web"].is_null() {
        event.play(host, team, &path, json!({})).await?;
    }
    loop {
        let problem = event.problem(host, team).await?;
        if let Some(link) = problem["stackOutputs"]["Web"].as_str() {
            println!(
                "  team {team} plays after {:.1} s",
                began.elapsed().as_secs_f64()
            );
            return injected_flag(link).await;
        }
        if began.elapsed() > PATIENCE {
            fail!("The containers did not start: {problem}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn compete(setup: &Setup) -> Result<()> {
    let host = Host::start(setup).await?;
    let mut events = vec![battle(&host).await?];
    if setup.has_simulator() {
        events.push(hello(&host).await?);
    }
    let mut flag = String::new();
    if setup.docker {
        let event = docker(&host).await?;
        flag = running(&host, &event, 0).await?;
        events.push(event);
    }
    let mut scores = Vec::new();
    for event in &events {
        scores.push(event.problem(&host, 0).await?["score"].take());
    }
    host.stop(setup)?;
    let host = Host::start(setup).await?;
    println!("restarted");
    for (event, score) in events.iter().zip(&scores) {
        let kept = event.problem(&host, 0).await?;
        expect(
            &format!("{} keeps its score", event.problem),
            &kept["score"],
            score,
        )?;
        if event.problem == DOCKER && running(&host, event, 0).await? != flag {
            fail!("The resumed containers have another flag.");
        }
    }
    for event in &events {
        println!("{} is torn down", event.problem);
        event.tear_down(&host).await?;
    }
    host.stop(setup)?;
    println!("{}", setup.run(&["clear", "--yes"])?);
    Ok(())
}

fn in_terminal(mut command: impl Iterator<Item = OsString>) -> Result<()> {
    rustix::process::setsid().map_err(io)?;
    rustix::process::ioctl_tiocsctty(std::io::stdin()).map_err(io)?;
    let program = command.next().unwrap_or_default();
    Err(io(Command::new(program).args(command).exec()))
}

fn main() -> std::process::ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    if std::env::args_os()
        .nth(1)
        .is_some_and(|first| first == IN_TERMINAL)
    {
        arguments.next();
        return report(in_terminal(arguments));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let done = runtime.map_err(io).and_then(|runtime| {
        let setup = Setup::parse()?;
        let done = runtime.block_on(compete(&setup));
        if done.is_err() {
            // Nothing of the test may outlive it; the failure itself is what gets reported.
            let _ = setup.run(&["down"]);
        }
        done
    });
    report(done.inspect(|()| println!("accepted")))
}

fn report(done: Result<()>) -> std::process::ExitCode {
    match done {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
