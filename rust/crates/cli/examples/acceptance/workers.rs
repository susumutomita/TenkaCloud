//! The competition on the Workers that the executable writes, run by the platform's own open
//! source runtime on the database server that Turso runs.

use std::ffi::OsStr;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tenkacloud_cloud::{Installer, Notify, Session, SimulatorSettings, SimulatorToken, Stop};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_https::http::ProxiedTransport;
use tenkacloud_worker::COMPATIBILITY_DATE;

use crate::event::{Site, battle, exchange, expect, hello, send};
use crate::terminal::Terminal;
use crate::{PATIENCE, Setup, Simulator, io, parity};

/// The platform's schedule fires each minute. Nothing here depends on how often it does.
const SCHEDULE: Duration = Duration::from_secs(15);
const ORGANIZATION: &str = "acme";
const NEIGHBOR: &str = "neighbor";

pub struct Servers {
    pub workerd: PathBuf,
    pub sqld: PathBuf,
}

/// A process that does not outlive the test. It ends without a warning, as an isolate does.
struct Running(Child);

impl Running {
    fn start(setup: &Setup, program: &Path, arguments: &[&OsStr]) -> Result<Self> {
        let mut command = setup.command(program.as_os_str());
        // What it says is of interest only if the test fails, and then all of it.
        let log = setup.home.path().join(format!(
            "{}.log",
            program.file_name().unwrap_or_default().display()
        ));
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log);
        let log = log.map_err(io)?;
        command.args(arguments).stdin(Stdio::null());
        command.stdout(log.try_clone().map_err(io)?).stderr(log);
        command.spawn().map(Self).map_err(io)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended by itself; there is nothing left to do then.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A database server without rows.
struct Database {
    address: String,
    _running: Running,
}

impl Database {
    async fn start(setup: &Setup, servers: &Servers, name: &str) -> Result<Self> {
        let listener = format!("127.0.0.1:{}", free_port()?);
        let directory = setup.home.path().join(name);
        let arguments: [&OsStr; 5] = [
            "--no-welcome".as_ref(),
            "--db-path".as_ref(),
            directory.as_os_str(),
            "--http-listen-addr".as_ref(),
            listener.as_ref(),
        ];
        let mut running = Running::start(setup, &servers.sqld, &arguments)?;
        let address = format!("http://{listener}");
        answers(&mut running, &address, "/health").await?;
        Ok(Self {
            address,
            _running: running,
        })
    }
}

fn free_port() -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(io)?;
    Ok(listener.local_addr().map_err(io)?.port())
}

struct Service<'a> {
    setup: &'a Setup,
    servers: &'a Servers,
    configuration: PathBuf,
    database: String,
    admin: String,
    participant: String,
    schedule: String,
}

/// A JSON string is also one in the runtime's configuration language.
fn quoted(text: impl Into<String>) -> String {
    Value::String(text.into()).to_string()
}

impl<'a> Service<'a> {
    fn new(
        setup: &'a Setup,
        servers: &'a Servers,
        database: String,
        simulator: Option<&SimulatorSettings>,
    ) -> Result<Self> {
        let ports = [free_port()?, free_port()?, free_port()?];
        let [admin, participant, schedule] = ports.map(|port| format!("http://127.0.0.1:{port}"));
        let output = setup.home.path().join("service");
        let build = ["cloud", "build", "--output"].map(OsStr::new);
        setup.run(&[&build[..], &[output.as_os_str()]].concat())?;
        let mut common = json!({});
        if let Some(settings) = simulator {
            let token = match &settings.token {
                SimulatorToken::Direct(token) => token.clone(),
                SimulatorToken::File(path) => std::fs::read_to_string(path).map_err(io)?,
            };
            common["simulator"] = json!({
                "endpoint": settings.endpoint, "token": token.trim(), "region": settings.region,
            });
        }
        let mut organizer = common.clone();
        organizer["role"] = json!("admin");
        organizer["origin"] = json!(admin);
        organizer["participantOrigin"] = json!(participant);
        common["role"] = json!("participant");
        common["origin"] = json!(participant);
        let mut text = String::from("using Workerd = import \"/workerd/workerd.capnp\";\n");
        for deployment in [organizer, common] {
            text.push_str(&worker(&output, &deployment, &database)?);
        }
        text.push_str(&format!(
            r#"const schedule :Workerd.Worker = (
  modules = [(name = "schedule.js", esModule = "export default {{ async fetch(request, env) {{ const {{ outcome }} = await env.ADMIN.scheduled({{ cron: '* * * * *' }}); return Response.json({{ outcome }}); }} }};")],
  compatibilityDate = "{COMPATIBILITY_DATE}",
  compatibilityFlags = ["service_binding_extra_handlers"],
  bindings = [(name = "ADMIN", service = "admin")],
);
const config :Workerd.Config = (
  services = [
    (name = "admin", worker = .admin),
    (name = "admin-assets", disk = {admin_assets}),
    (name = "participant", worker = .participant),
    (name = "participant-assets", disk = {participant_assets}),
    (name = "schedule", worker = .schedule),
    (name = "internet", network = (allow = ["public", "private"])),
  ],
  sockets = [
    (name = "admin", address = "127.0.0.1:{}", http = (), service = "admin"),
    (name = "participant", address = "127.0.0.1:{}", http = (), service = "participant"),
    (name = "schedule", address = "127.0.0.1:{}", http = (), service = "schedule"),
  ],
);
"#,
            ports[0],
            ports[1],
            ports[2],
            admin_assets = quoted(output.join("admin/assets").to_string_lossy()),
            participant_assets = quoted(output.join("participant/assets").to_string_lossy()),
        ));
        let configuration = output.join("service.capnp");
        std::fs::write(&configuration, text).map_err(io)?;
        Ok(Self {
            setup,
            servers,
            configuration,
            database,
            admin,
            participant,
            schedule,
        })
    }

    async fn start(&self) -> Result<Running> {
        let arguments = ["serve", "--experimental"].map(OsStr::new);
        let arguments = [&arguments[..], &[self.configuration.as_os_str()]].concat();
        let mut running = Running::start(self.setup, &self.servers.workerd, &arguments)?;
        for origin in [&self.admin, &self.participant] {
            answers(&mut running, origin, "/healthz").await?;
        }
        Ok(running)
    }

    /// The organizer key of a new organization, as its operator sees it.
    async fn create(&self, organization: &str) -> Result<String> {
        let arguments = ["cloud", "create", "--organization", organization].map(OsStr::new);
        let environment = [("TURSO_DATABASE_URL", self.database.as_str())];
        let mut terminal = Terminal::open(self.setup, &arguments, &environment)?;
        terminal.wait_for("Created the organization").await?;
        terminal.after("Organizer key (shown once): ")
    }

    async fn enter(&self, key: &str) -> Result<Site> {
        Site::enter(self.admin.clone(), self.participant.clone(), key).await
    }

    /// What the platform does all the time.
    async fn fire(&self) -> Result<()> {
        loop {
            tokio::time::sleep(SCHEDULE).await;
            // It goes on when the runtime does not run for a moment.
            if let Ok((_, answer)) = exchange(&self.schedule, "", "GET", "/", Value::Null).await
                && answer["outcome"] != "ok"
            {
                fail!("The schedule failed: {answer}");
            }
        }
    }
}

/// The deployed files of one role, with `main` as what runs. A path is relative to `output`.
fn modules(output: &Path, role: &str, main: &str) -> Result<String> {
    let mut modules = vec![(main.to_owned(), main == "worker.js")];
    for entry in std::fs::read_dir(output.join(role).join("modules")).map_err(io)? {
        let name = entry
            .map_err(io)?
            .file_name()
            .to_string_lossy()
            .into_owned();
        if name != "worker.js" {
            modules.push((name, true));
        }
    }
    let modules = modules.into_iter().map(|(name, deployed)| {
        let kind = match name.rsplit_once('.') {
            Some((_, "js")) => "esModule",
            Some((_, "wasm")) => "wasm",
            Some((_, "txt")) => "text",
            _ => fail!("Unknown module {name}."),
        };
        let path = if deployed {
            format!("{role}/modules/{name}")
        } else {
            name.clone()
        };
        Ok(format!("(name = \"{name}\", {kind} = embed \"{path}\")"))
    });
    Ok(modules.collect::<Result<Vec<_>>>()?.join(", "))
}

fn worker(output: &Path, deployment: &Value, database: &str) -> Result<String> {
    let role = deployment["role"].as_str().unwrap_or_default();
    Ok(format!(
        r#"const {role} :Workerd.Worker = (
  modules = [{}],
  compatibilityDate = "{COMPATIBILITY_DATE}",
  bindings = [
    (name = "DEPLOYMENT", json = {}),
    (name = "MASTER_KEY", text = "{}"),
    (name = "DATABASE_URL", text = {}),
    (name = "ASSETS", service = "{role}-assets"),
    (name = "ATTENDANT", service = (name = "{role}", entrypoint = "Attendant")),
  ],
);
"#,
        modules(output, role, "worker.js")?,
        quoted(deployment.to_string()),
        "7".repeat(64),
        quoted(database),
    ))
}

/// Plays one script in this process and inside a Worker, each on a database of its own.
async fn decide_alike(setup: &Setup, servers: &Servers) -> Result<()> {
    println!("native and Worker");
    let output = setup.home.path().join("service");
    std::fs::write(output.join("parity.js"), include_str!("parity.js")).map_err(io)?;
    let native = Database::start(setup, servers, "native").await?;
    let worker = Database::start(setup, servers, "worker").await?;
    let port = free_port()?;
    let [admin, participant] = parity::deployments();
    let configuration = output.join("parity.capnp");
    let text = format!(
        r#"using Workerd = import "/workerd/workerd.capnp";
const parity :Workerd.Worker = (
  modules = [{}],
  compatibilityDate = "{COMPATIBILITY_DATE}",
  bindings = [
    (name = "ADMIN", json = {}),
    (name = "PARTICIPANT", json = {}),
    (name = "DATABASE_URL", text = {}),
  ],
);
const config :Workerd.Config = (
  services = [
    (name = "parity", worker = .parity),
    (name = "internet", network = (allow = ["private"])),
  ],
  sockets = [(name = "parity", address = "127.0.0.1:{port}", http = (), service = "parity")],
);
"#,
        modules(&output, "admin", "parity.js")?,
        quoted(admin.to_string()),
        quoted(participant.to_string()),
        quoted(&*worker.address),
    );
    std::fs::write(&configuration, text).map_err(io)?;
    let arguments = ["serve".as_ref(), configuration.as_os_str()];
    let _running = Running::start(setup, &servers.workerd, &arguments)?;
    listening(port).await?;
    let catalog = std::fs::read_to_string(output.join("admin/modules/catalog.txt")).map_err(io)?;
    let databases = [&*native.address, &*worker.address];
    parity::compare(databases, &format!("http://127.0.0.1:{port}"), &catalog).await
}

async fn listening(port: u16) -> Result<()> {
    let began = Instant::now();
    while tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .is_err()
    {
        if began.elapsed() > PATIENCE {
            fail!("Nothing listens on port {port}.");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

async fn answers(running: &mut Running, origin: &str, path: &str) -> Result<()> {
    let began = Instant::now();
    loop {
        if let Ok((200, _)) = exchange(origin, "", "GET", path, Value::Null).await {
            return Ok(());
        }
        if let Some(status) = running.0.try_wait().map_err(io)? {
            fail!("The server of {origin} ended with {status}.");
        }
        if began.elapsed() > PATIENCE {
            fail!("{origin} does not answer.");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn compete(setup: &Setup, servers: &Servers) -> Result<()> {
    let done = match &setup.simulator {
        Simulator::Binary(binary) => {
            let platform: Rc<dyn Platform> = Rc::new(LocalPlatform);
            let notify = Notify::new(|_| ());
            let installer = Installer::new(
                Rc::new(ProxiedTransport),
                Rc::clone(&platform),
                notify.clone(),
            );
            let session = Session {
                data_directory: setup.home.path(),
                binary: Some(binary),
                battle_bundle: None,
                update: false,
                installer: &installer,
                platform: &platform,
                notify: &notify,
            };
            let (_stopping, stop) = Stop::channel();
            let run =
                async |settings: &SimulatorSettings, _| hold(setup, servers, Some(settings)).await;
            session.host(&stop, run).await
        }
        _ => hold(setup, servers, None).await,
    };
    if done.is_err() {
        for server in [&servers.sqld, &servers.workerd] {
            let name = server.file_name().unwrap_or_default().display();
            let log = setup.home.path().join(format!("{name}.log"));
            let log = std::fs::read_to_string(log).unwrap_or_default();
            eprintln!("--- {name}\n{log}");
        }
    }
    done
}

async fn hold(
    setup: &Setup,
    servers: &Servers,
    simulator: Option<&SimulatorSettings>,
) -> Result<()> {
    let database = Database::start(setup, servers, "rows").await?;
    let service = Service::new(setup, servers, database.address.clone(), simulator)?;
    tokio::select! {
        done = play(&service, simulator.is_some()) => done?,
        failed = service.fire() => failed?,
    }
    decide_alike(setup, servers).await
}

async fn play(service: &Service<'_>, simulated: bool) -> Result<()> {
    let key = service.create(ORGANIZATION).await?;
    let neighbor = service.create(NEIGHBOR).await?;
    let running = service.start().await?;
    println!("service ready");
    for unknown in [
        key.replacen(ORGANIZATION, "nobody", 1),
        key.replacen(ORGANIZATION, NEIGHBOR, 1),
    ] {
        let login = json!({ "key": unknown });
        let answer = exchange(&service.admin, "", "POST", "/api/host/login", login).await?;
        expect(
            "a foreign key is refused with",
            &json!(answer.0),
            &json!(401),
        )?;
    }
    let neighbor = service.enter(&neighbor).await?;
    let site = service.enter(&key).await?;
    let mut events = vec![battle(&site).await?];
    if simulated {
        events.push(hello(&site).await?);
    }
    let mut scores = Vec::<Value>::new();
    for event in &events {
        let answer = exchange(
            &site.admin,
            &neighbor.organizer,
            "GET",
            &event.path,
            Value::Null,
        )
        .await?;
        expect(
            "the neighbor's organizer sees",
            &json!(answer.0),
            &json!(404),
        )?;
        scores.push(event.problem(&site, 0).await?["score"].take());
    }
    let listed = send(
        &site.admin,
        &neighbor.organizer,
        "GET",
        "/api/events",
        Value::Null,
    )
    .await?;
    println!("  the neighbor lists {listed}");
    drop(running);
    let running = service.start().await?;
    println!("restarted");
    for (event, score) in events.iter().zip(&scores) {
        let kept = event.problem(&site, 0).await?;
        let what = format!("{} keeps its score", event.problem);
        expect(&what, &kept["score"], score)?;
    }
    let mut last = running;
    for event in &events {
        println!("{} is torn down", event.problem);
        site.organize("DELETE", &event.path, Value::Null).await?;
        // Whoever accepted that is gone. The schedule finds it.
        drop(last);
        last = service.start().await?;
        event.wait(&site, "TEARDOWN", "DELETED").await?;
    }
    Ok(())
}
