//! The competition on the shared service: the executable as a process of its own, or the Workers
//! that it writes, run by the platform's own open source runtime. Its rows are on the database server
//! that Turso runs, or in D1, which that runtime brings.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tenkacloud_cloud::{SimulatorSettings, SimulatorToken};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_worker::COMPATIBILITY_DATE;

use crate::amazon::Amazon;
use crate::event::{
    BATTLE, Event, Site, battle, exchange, expect, hello, hidden, practice, refused, register,
    rematch, send, unattended,
};
use crate::function::{Billed, Pool};
use crate::members::Company;
use crate::platform::Cloudflare;
use crate::terminal::Terminal;
use crate::{PATIENCE, SAMPLES, Setup, command, io, load, members, parity, platform};

/// The platform's schedule fires each minute. Nothing here depends on how often it does.
const SCHEDULE: Duration = Duration::from_secs(15);
/// How many processes serve the 100 people.
const PROCESSES: usize = 3;
const SERVICE: &str = "rehearsal";
const ROLES: [&str; 2] = ["admin", "participant"];
const ORGANIZATION: &str = "acme";
const NEIGHBOR: &str = "neighbor";
const PRACTICE_SEATS: usize = 2;
/// A team's own cloud account.
const CONNECTION: &str = "/api/admin/team-cloud-credentials/azure/alpha";

pub struct Servers {
    /// Runs the Workers, if they are what is tested.
    pub workerd: Option<PathBuf>,
    /// Whether the executable runs as a function on AWS Lambda.
    pub function: bool,
    /// Without it the Workers use D1.
    pub sqld: Option<PathBuf>,
}

/// How the operator's commands find the rows of the service.
#[derive(Clone)]
pub enum Operator {
    /// By the address of the server that has them.
    Server(String),
    /// By the name of the service, in the account with this API.
    Account(String),
}

impl Operator {
    pub fn environment(&self) -> Vec<(&str, &str)> {
        match self {
            Self::Server(address) => vec![("TURSO_DATABASE_URL", address)],
            Self::Account(api) => platform::environment(api),
        }
    }
    fn options(&self) -> &'static [&'static str] {
        match self {
            Self::Server(_) => &[],
            Self::Account(_) => &["--name", SERVICE],
        }
    }
}

/// A process that does not outlive the test. It ends without a warning, as an isolate does.
pub struct Running(pub Child);

impl Running {
    fn start(setup: &Setup, program: &Path, arguments: &[&OsStr]) -> Result<Self> {
        Self::start_with(setup, program, arguments, &[])
    }
    fn start_with(
        setup: &Setup,
        program: &Path,
        arguments: &[&OsStr],
        environment: &[(&str, &str)],
    ) -> Result<Self> {
        Self::spawn(setup.home.path(), program, arguments, environment)
    }
    /// With its log in the directory `home`.
    pub fn spawn(
        home: &Path,
        program: &Path,
        arguments: &[&OsStr],
        environment: &[(&str, &str)],
    ) -> Result<Self> {
        let mut command = command(home, program.as_os_str());
        // What it says is of interest only if the test fails, and then all of it.
        let log = home.join(format!(
            "{}.log",
            program.file_name().unwrap_or_default().display()
        ));
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log);
        let log = log.map_err(io)?;
        command.args(arguments).envs(environment.iter().copied());
        command.stdin(Stdio::null());
        command.stdout(log.try_clone().map_err(io)?).stderr(log);
        command.spawn().map(Self).map_err(io)
    }
}

/// What answers for a service until it is dropped.
enum Alive {
    Process(Running),
    /// The APIs stay. Only the processes behind them end.
    Function(Rc<Pool>),
}

impl Alive {
    fn processes(&self) -> Vec<u32> {
        match self {
            Self::Process(running) => vec![running.0.id()],
            Self::Function(pool) => pool.processes().1,
        }
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        if let Self::Function(pool) = self {
            pool.end();
        }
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
    /// Where it tells how much it read and wrote, and by what names.
    statistics: (String, &'static str, [&'static str; 3]),
    _running: Running,
}

impl Database {
    async fn start(setup: &Setup, servers: &Servers, name: &str) -> Result<Self> {
        let Some(sqld) = &servers.sqld else {
            return Self::start_d1(setup, servers, name).await;
        };
        let listener = format!("127.0.0.1:{}", free_port()?);
        let directory = setup.home.path().join(name);
        let statistics = format!("127.0.0.1:{}", free_port()?);
        let arguments: [&OsStr; 7] = [
            "--no-welcome".as_ref(),
            "--db-path".as_ref(),
            directory.as_os_str(),
            "--http-listen-addr".as_ref(),
            listener.as_ref(),
            "--admin-listen-addr".as_ref(),
            statistics.as_ref(),
        ];
        let mut running = Running::start(setup, sqld, &arguments)?;
        let address = format!("http://{listener}");
        answers(&mut running, &address, "/health").await?;
        let counted = [
            "rows_read_count",
            "rows_written_count",
            "storage_bytes_used",
        ];
        Ok(Self {
            address,
            statistics: (
                format!("http://{statistics}"),
                "/v1/namespaces/default/stats",
                counted,
            ),
            _running: running,
        })
    }

    /// In a process of its own, because the rows outlive that of the Workers.
    async fn start_d1(setup: &Setup, servers: &Servers, name: &str) -> Result<Self> {
        let Some(workerd) = &servers.workerd else {
            fail!("Only the Workers use D1.");
        };
        let directory = setup.home.path().join(name);
        std::fs::create_dir_all(directory.join("rows")).map_err(io)?;
        std::fs::write(directory.join("d1.js"), include_str!("d1.js")).map_err(io)?;
        let listener = format!("127.0.0.1:{}", free_port()?);
        let text = format!(
            r#"using Workerd = import "/workerd/workerd.capnp";
const d1 :Workerd.Worker = (
  modules = [(name = "d1.js", bundled = "/workerd/d1.js")],
  compatibilityDate = "{COMPATIBILITY_DATE}",
  durableObjectNamespaces = [(className = "D1Database", uniqueKey = "d1", enableSql = true)],
  durableObjectStorage = (localDisk = "rows"),
  bindings = [(name = "DATABASE", durableObjectNamespace = "D1Database")],
);
const limited :Workerd.Worker = (
  modules = [(name = "limited.js", esModule = embed "d1.js")],
  compatibilityDate = "{COMPATIBILITY_DATE}",
  bindings = [(name = "D1", service = (name = "d1", props = (json = "{{\"database\":\"rows\"}}")))],
);
const config :Workerd.Config = (
  services = [
    (name = "d1", worker = .d1),
    (name = "limited", worker = .limited),
    (name = "rows", disk = (path = {}, writable = true)),
  ],
  sockets = [(name = "d1", address = "{listener}", http = (), service = "limited")],
);
"#,
            quoted(directory.join("rows").to_string_lossy()),
        );
        let configuration = directory.join("d1.capnp");
        std::fs::write(&configuration, text).map_err(io)?;
        let arguments = ["serve".as_ref(), "--experimental".as_ref()];
        let arguments = [&arguments[..], &[configuration.as_os_str()]].concat();
        let mut running = Running::start(setup, workerd, &arguments)?;
        let address = format!("http://{listener}");
        answers(&mut running, &address, "/usage").await?;
        Ok(Self {
            statistics: (address.clone(), "/usage", ["read", "written", "stored"]),
            address,
            _running: running,
        })
    }
}

fn free_port() -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(io)?;
    Ok(listener.local_addr().map_err(io)?.port())
}

/// What runs a service.
enum Host<'a> {
    Workers {
        workerd: &'a Path,
        configuration: PathBuf,
        schedule: String,
    },
    /// The executable itself, with these arguments.
    Process(Vec<String>),
    /// The executable as a function in an AWS account, to which it deployed itself.
    Function(Amazon),
}

struct Service<'a> {
    setup: &'a Setup,
    host: Host<'a>,
    /// The address of the database.
    database: String,
    operator: Operator,
    admin: String,
    participant: String,
}

/// A JSON string is also one in the runtime's configuration language.
fn quoted(text: impl Into<String>) -> String {
    Value::String(text.into()).to_string()
}

impl<'a> Service<'a> {
    /// The executable as the service whose key this machine keeps.
    fn process(
        setup: &'a Setup,
        database: String,
        simulator: Option<&SimulatorSettings>,
        options: &[&str],
    ) -> Result<Self> {
        let ports = [free_port()?, free_port()?].map(|port| port.to_string());
        let [admin, participant] = ports
            .each_ref()
            .map(|port| format!("http://127.0.0.1:{port}"));
        let mut arguments = [
            &["cloud", "serve", "--name", SERVICE, "--catalog", SAMPLES][..],
            &["--admin-origin", &admin, "--admin-port", &ports[0]],
            &["--participant-origin", &participant],
            &["--participant-port", &ports[1]],
            options,
        ]
        .concat();
        let token = match simulator.map(|settings| &settings.token) {
            Some(SimulatorToken::File(path)) => {
                vec!["--simulator-token-file".into(), path.to_string_lossy()]
            }
            Some(SimulatorToken::Direct(token)) => vec!["--simulator-token".into(), token.into()],
            None => Vec::new(),
        };
        if let Some(settings) = simulator {
            arguments.extend(["--simulator-endpoint", &settings.endpoint]);
            arguments.extend(["--simulator-region", &settings.region]);
        }
        let token = token.iter().map(|part: &Cow<'_, str>| &**part);
        let arguments = arguments.into_iter().chain(token).map(str::to_owned);
        Ok(Self {
            setup,
            host: Host::Process(arguments.collect()),
            operator: Operator::Server(database.clone()),
            database,
            admin,
            participant,
        })
    }

    /// Has the executable deploy itself as a function.
    async fn function(
        setup: &'a Setup,
        database: String,
        simulator: Option<&SimulatorSettings>,
        options: &[&str],
    ) -> Result<Self> {
        let ports = [free_port()?, free_port()?];
        let [admin, participant] = ports.map(|port| format!("http://127.0.0.1:{port}"));
        let stack = format!("tenkacloud-{SERVICE}");
        let amazon = Amazon::start(setup.home.path(), ports, &stack, &database).await?;
        let service = Self {
            setup,
            host: Host::Function(amazon),
            operator: Operator::Server(database.clone()),
            database,
            admin,
            participant,
        };
        // The first time it finds the region, creates the database and builds what it deploys.
        let built = setup.home.path().join("built");
        let build = format!("cp '{}' '{}'", setup.binary.display(), built.display());
        let built = built.to_string_lossy();
        let first = [options, &["--executable", &built, "--build", &build]].concat();
        let said = service.deploy_function(&first).await?;
        for expected in [
            &*service.admin,
            &*service.participant,
            "Account 111122223333 in ap-southeast-2",
            "This account may not use ap-northeast-1",
            &format!("The database {stack} is created in the account organizer on Turso."),
            "This one gets a second group in aws-ap-southeast-2, near the service.",
        ] {
            if !said.contains(expected) {
                fail!("The deployment does not say {expected}: {said}");
            }
        }
        if said.contains("database-token") {
            fail!("The deployment shows a secret: {said}");
        }
        let Host::Function(amazon) = &service.host else {
            fail!("The service is no function.");
        };
        // The account itself knows the database from now on.
        amazon.without_turso()?;
        recover(setup, &said, "aws", &amazon.environment()).await?;
        if let Some(settings) = simulator {
            let token = match &settings.token {
                SimulatorToken::File(path) => ("TOKEN_FILE", path.to_string_lossy().into()),
                SimulatorToken::Direct(token) => ("TOKEN", token.clone()),
            };
            let region = ("REGION", settings.region.clone());
            let told = [("ENDPOINT", settings.endpoint.clone()), region, token];
            let told = told.map(|(name, value)| (format!("TENKACLOUD_SIMULATOR_{name}"), value));
            amazon.pool.tell(told.into());
        }
        Ok(service)
    }

    async fn deploy_function(&self, options: &[&str]) -> Result<String> {
        let deploy = ["deploy", "--catalog", SAMPLES];
        self.in_its_account(&[&deploy[..], options].concat()).await
    }

    /// Runs a command on the function as its operator.
    async fn in_its_account(&self, command: &[&str]) -> Result<String> {
        self.with_token(None, command).await
    }

    async fn with_token(&self, token: Option<&str>, command: &[&str]) -> Result<String> {
        let Host::Function(amazon) = &self.host else {
            fail!("The service is no function.");
        };
        let service = ["--name", SERVICE, "--yes"];
        let arguments = match command[0] {
            "deploy" => [&["deploy", "aws"], &service[..], &command[1..]].concat(),
            "remove" => [&["destroy", "aws"], &service[..], &command[1..]].concat(),
            _ => [
                &["cloud"],
                &command[..1],
                &["--to", "aws"],
                &service[..],
                &command[1..],
            ]
            .concat(),
        };
        let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
        let mut environment = amazon.environment();
        environment.extend(token.map(|token| ("TURSO_AUTH_TOKEN", token)));
        self.setup.run_aside(&arguments, &environment).await
    }

    fn workers(
        setup: &'a Setup,
        workerd: &'a Path,
        platform: &Cloudflare,
        database: String,
        simulator: Option<&SimulatorSettings>,
        name: &str,
    ) -> Result<Self> {
        let ports = [free_port()?, free_port()?, free_port()?];
        let [admin, participant, schedule] = ports.map(|port| format!("http://127.0.0.1:{port}"));
        let mut additions = json!({});
        if let Some(settings) = simulator {
            let token = match &settings.token {
                SimulatorToken::Direct(token) => token.clone(),
                SimulatorToken::File(path) => std::fs::read_to_string(path).map_err(io)?,
            };
            additions["simulator"] = json!({
                "endpoint": settings.endpoint, "token": token.trim(), "region": settings.region,
            });
        }
        let mut text = String::from("using Workerd = import \"/workerd/workerd.capnp\";\n");
        let mut operator = Operator::Server(database.clone());
        for role in ROLES {
            let mut metadata = platform.script(&script(role))?.metadata;
            for binding in metadata["bindings"].as_array_mut().into_iter().flatten() {
                match binding["name"].as_str() {
                    // The names of the platform lead to this machine.
                    Some("DEPLOYMENT") => {
                        let deployment = &mut binding["json"];
                        if let Some(simulator) = additions.get("simulator") {
                            deployment["simulator"] = simulator.clone();
                        }
                        for (name, origin) in
                            [("origin", role), ("participantOrigin", "participant")]
                        {
                            let deployed =
                                format!("https://{}.rehearsal.workers.dev", script(origin));
                            let local = if origin == "admin" {
                                &admin
                            } else {
                                &participant
                            };
                            match deployment.get_mut(name) {
                                Some(origin) if *origin == *deployed => *origin = json!(local),
                                None if name != "origin" && role != "admin" => {}
                                other => fail!("The {name} of {role} is {other:?}."),
                            }
                        }
                    }
                    Some("DATABASE_URL") => binding["text"] = json!(database),
                    Some("DB") => operator = Operator::Account(platform.address.clone()),
                    _ => {}
                }
            }
            text.push_str(&worker(&platform.files, role, &metadata)?);
        }
        let assets = |role| {
            let directory = platform.files.join(script(role)).join("assets");
            quoted(directory.to_string_lossy())
        };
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
    (name = "d1", external = (address = "{d1}", http = ())),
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
            d1 = database.trim_start_matches("http://"),
            admin_assets = assets("admin"),
            participant_assets = assets("participant"),
        ));
        let configuration = platform.files.join(format!("{name}.capnp"));
        std::fs::write(&configuration, text).map_err(io)?;
        Ok(Self {
            setup,
            host: Host::Workers {
                workerd,
                configuration,
                schedule,
            },
            database,
            operator,
            admin,
            participant,
        })
    }

    async fn start(&self) -> Result<Alive> {
        let mut running = match &self.host {
            Host::Function(Amazon { pool, .. }) => {
                for origin in [&self.admin, &self.participant] {
                    let answer = exchange(origin, "", "GET", "/healthz", Value::Null).await?;
                    pool.check()?;
                    expect("the function is well", &json!(answer.0), &json!(200))?;
                }
                return Ok(Alive::Function(Rc::clone(pool)));
            }
            Host::Workers {
                workerd,
                configuration,
                ..
            } => {
                let arguments = ["serve", "--experimental"].map(OsStr::new);
                let arguments = [&arguments[..], &[configuration.as_os_str()]].concat();
                Running::start(self.setup, workerd, &arguments)?
            }
            Host::Process(arguments) => {
                let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
                let environment = [("TURSO_DATABASE_URL", &*self.database)];
                Running::start_with(self.setup, &self.setup.binary, &arguments, &environment)?
            }
        };
        for origin in [&self.admin, &self.participant] {
            answers(&mut running, origin, "/healthz").await?;
        }
        Ok(Alive::Process(running))
    }

    /// The organizer key of a new organization, as its operator sees it.
    async fn create(&self, organization: &str) -> Result<String> {
        let mut arguments = vec!["cloud", "create", "--organization", organization];
        let environment = match &self.host {
            Host::Function(amazon) => {
                arguments.extend(["--to", "aws", "--name", SERVICE]);
                amazon.environment()
            }
            _ => {
                arguments.extend(self.operator.options());
                self.operator.environment()
            }
        };
        let arguments: Vec<&OsStr> = arguments.into_iter().map(OsStr::new).collect();
        let mut terminal = Terminal::open(self.setup, &arguments, &environment)?;
        terminal.wait_for("Created the organization").await?;
        terminal.after("Organizer key (shown once): ")
    }

    async fn enter(&self, key: &str) -> Result<Site> {
        Site::enter(self.admin.clone(), self.participant.clone(), key).await
    }

    /// What the platform of the Workers does all the time.
    async fn fire(&self) -> Result<()> {
        let schedule = match &self.host {
            // A process looks by itself.
            Host::Process(_) => return std::future::pending().await,
            Host::Workers { schedule, .. } => schedule,
            Host::Function(Amazon { pool, .. }) => loop {
                tokio::time::sleep(SCHEDULE).await;
                // It goes on when the test ends the function.
                let _ = pool.invoke(json!({ "tenkacloud": "look" })).await;
                pool.check()?;
            },
        };
        loop {
            tokio::time::sleep(SCHEDULE).await;
            // It goes on when the runtime does not run for a moment.
            if let Ok(answer) = fire_once(schedule).await
                && answer["outcome"] != "ok"
            {
                fail!("The schedule failed: {answer}");
            }
        }
    }
}

async fn fire_once(schedule: &str) -> Result<Value> {
    Ok(exchange(schedule, "", "GET", "/", Value::Null).await?.1)
}

/// What the platform and the database would charge for, as far as it can be counted here.
#[derive(Clone, Copy)]
struct Usage {
    processor_ms: f64,
    read: f64,
    written: f64,
    transferred: u64,
    stored: f64,
    /// What AWS Lambda would have on its bill.
    billed: Billed,
}

impl Usage {
    async fn of(
        services: &[(Alive, Service<'_>)],
        database: &Database,
        way: &load::Way,
    ) -> Result<Self> {
        let used = services
            .iter()
            .flat_map(|(alive, _)| alive.processes())
            .map(load::processor_ms);
        let (statistics, path, [read, written, stored]) = &database.statistics;
        let rows = send(statistics, "", "GET", path, Value::Null).await?;
        let rows = |name: &str| rows[name].as_f64().unwrap_or(f64::NAN);
        Ok(Self {
            processor_ms: used.sum::<Result<f64>>()?,
            read: rows(read),
            written: rows(written),
            transferred: way.transferred.get(),
            stored: rows(stored),
            billed: services.iter().fold(Billed::default(), |sum, (alive, _)| {
                let Alive::Function(pool) = alive else {
                    return sum;
                };
                let more = pool.billed();
                Billed {
                    invocations: sum.invocations + more.invocations,
                    milliseconds: sum.milliseconds + more.milliseconds,
                    sent: sum.sent + more.sent,
                }
            }),
        })
    }
    fn print_since(self, before: Self) {
        println!(
            "  {:.1} s of processor time, {} rows read, {} rows written, {:.1} MB between the service and the database, {:.1} MB stored",
            (self.processor_ms - before.processor_ms) / 1_000.0,
            self.read - before.read,
            self.written - before.written,
            (self.transferred - before.transferred) as f64 / 1e6,
            self.stored / 1e6,
        );
        let events = self.billed.invocations - before.billed.invocations;
        if events > 0 {
            println!(
                "  {events} events of a function, which took {:.0} s and sent {:.2} MB",
                (self.billed.milliseconds - before.billed.milliseconds) / 1_000.0,
                (self.billed.sent - before.billed.sent) as f64 / 1e6,
            );
        }
    }
}

fn script(role: &str) -> String {
    format!("{SERVICE}-{role}")
}

fn check_organizations(said: &str, platform: &str) -> Result<()> {
    let direct =
        format!("tenkacloud reset {platform} --name {SERVICE} --organization {ORGANIZATION}");
    let invite = format!(
        "tenkacloud cloud invite-owner --to {platform} --name {SERVICE} --organization {}",
        members::COMPANY
    );
    if !said.lines().any(|s| s == direct)
        || !said.lines().any(|s| s == invite)
        || said.contains("Organizer key (shown once)")
        || said.contains("#open=")
        || said.contains("Created the organization")
    {
        fail!("Missing sign-in instructions for existing organizations on {platform}.");
    }
    Ok(())
}

/// Paste exactly the last line from the redirected first deployment back into a terminal.
async fn recover(setup: &Setup, said: &str, target: &str, env: &[(&str, &str)]) -> Result<()> {
    let command = said.trim_end().lines().last().unwrap_or_default();
    if command != format!("tenkacloud reset {target} --name {SERVICE}")
        || said.contains("Organizer key (shown once)")
        || said.contains("#open=")
    {
        fail!("The redirected deployment must end with a private-terminal recovery command.");
    }
    let args: Vec<_> = command.split_whitespace().skip(1).map(OsStr::new).collect();
    for yes in [false, true] {
        let mut terminal = Terminal::open(setup, &args, env)?;
        terminal.confirm_reset(yes).await?;
        let shown = terminal.shown();
        if !shown.contains("service rehearsal, organization main")
            || (target == "aws" && !shown.contains("AWS account 111122223333 in ap-southeast-2"))
        {
            fail!("The confirmation did not identify the deployment.");
        }
    }
    Ok(())
}

/// Has the executable deploy the service, as its operator does.
async fn deploy(
    setup: &Setup,
    platform: &Cloudflare,
    database: Option<&str>,
    options: &[&str],
) -> Result<()> {
    let arguments = [
        "deploy",
        "cloudflare",
        "--yes",
        "--name",
        SERVICE,
        "--catalog",
        SAMPLES,
    ];
    let arguments: Vec<&OsStr> = arguments.iter().chain(options).map(OsStr::new).collect();
    let mut environment = platform::environment(&platform.address);
    environment.extend(database.map(|address| ("TURSO_DATABASE_URL", address)));
    let said = setup.run_aside(&arguments, &environment).await?;
    if said.contains("Created the organization main.") {
        recover(setup, &said, "cloudflare", &environment).await?;
    }
    if options.contains(&"--require-identity")
        && (!said.contains("Sign in through your company")
            || said.contains("tenkacloud reset ")
            || said.contains("Invitation of an owner (shown once)"))
    {
        fail!("A service requiring company sign-in must offer only owner invitations.");
    }
    if said.contains(platform::TOKEN) {
        fail!("The deployment shows its token: {said}");
    }
    let published = json!({ "enabled": true, "previews_enabled": false });
    let every_minute = json!([{ "cron": "* * * * *" }]);
    for role in ROLES {
        let settings = platform.script(&script(role))?.settings;
        let latest = |what: &str| settings.iter().rfind(|(name, _)| name == what);
        let schedule = latest("schedules").map(|(_, value)| value);
        let expected = (role == "admin").then_some(&every_minute);
        if schedule != expected || latest("subdomain").map(|(_, value)| value) != Some(&published) {
            fail!("{role} was set up with {settings:?}.");
        }
    }
    Ok(())
}

/// The deployed files of one role, with `main` as what runs. A path is relative to `output`.
fn modules(output: &Path, role: &str, main: &str) -> Result<String> {
    let role = &script(role);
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

/// The configuration of the runtime for what was deployed.
fn worker(files: &Path, role: &str, metadata: &Value) -> Result<String> {
    let (mut bindings, mut objects) = (Vec::new(), Vec::new());
    for binding in metadata["bindings"].as_array().into_iter().flatten() {
        let name = quoted(binding["name"].as_str().unwrap_or_default());
        let value = match binding["type"].as_str() {
            Some("json") => format!("json = {}", quoted(binding["json"].to_string())),
            Some("plain_text" | "secret_text") => format!("text = {}", binding["text"]),
            Some("assets") => format!("service = \"{role}-assets\""),
            Some("d1") if binding["database_id"] == platform::DATABASE => {
                // The same code that Cloudflare gives a Worker, in front of the server of this test.
                let inner = r#"innerBindings = [(name = "fetcher", service = "d1")]"#;
                format!(r#"wrapped = (moduleName = "cloudflare-internal:d1-api", {inner})"#)
            }
            Some("durable_object_namespace") => {
                let class = &binding["class_name"];
                objects.push(format!(
                    r#"(className = {class}, uniqueKey = "{role}", enableSql = true)"#
                ));
                format!("durableObjectNamespace = {class}")
            }
            // This runtime cannot count; the service counts by itself too.
            Some("ratelimit") if binding["simple"]["period"] == 60 => continue,
            _ => fail!("Unknown binding {binding}."),
        };
        bindings.push(format!("(name = {name}, {value})"));
    }
    Ok(format!(
        "const {role} :Workerd.Worker = (
  modules = [{}],
  compatibilityDate = {},
  bindings = [{}],
  durableObjectNamespaces = [{}],
  durableObjectStorage = (inMemory = void),
);
",
        modules(
            files,
            role,
            metadata["main_module"].as_str().unwrap_or_default()
        )?,
        metadata["compatibility_date"],
        bindings.join(", "),
        objects.join(", "),
    ))
}

/// Gives the deployed Workers the AWS problems too, which only a service with accounts there gets.
async fn simulated_problems(setup: &Setup, platform: &Cloudflare) -> Result<()> {
    let built = setup.home.path().join("with-aws");
    let arguments = ["cloud", "build", "--catalog", SAMPLES, "--other-clouds"];
    let mut arguments = arguments.map(OsStr::new).to_vec();
    arguments.extend([OsStr::new("--output"), built.as_os_str()]);
    setup.run_aside(&arguments, &[]).await?;
    for role in ROLES {
        let file = Path::new("modules/catalog.txt");
        let deployed = platform.files.join(script(role)).join(file);
        std::fs::copy(built.join(role).join(file), deployed).map_err(io)?;
    }
    Ok(())
}

/// Has the operator add problems of their own, and deploy them without naming any others.
async fn own_problems(
    setup: &Setup,
    workerd: &Path,
    platform: &Cloudflare,
    (rows, database): (&str, Option<&str>),
) -> Result<()> {
    println!("problems of the operator's own are deployed");
    let folder = setup.home.path().join("my-problems");
    let battle = Path::new("battles").join(BATTLE);
    copy(
        &Path::new(SAMPLES).with_extension("").join(&battle),
        &folder.join(&battle),
    )?;
    let aws = setup.home.path().join("my-aws-problems");
    for (step, folder, more) in [
        ("init", &aws, None),
        ("add", &aws, None),
        ("add", &folder, Some("--allow-code")),
    ] {
        let mut arguments = vec!["pack".as_ref(), step.as_ref(), folder.as_os_str()];
        arguments.extend(more.map(OsStr::new));
        setup.run_aside(&arguments, &[]).await?;
    }
    let mut environment = platform::environment(&platform.address);
    environment.extend(database.map(|address| ("TURSO_DATABASE_URL", address)));
    let again = async |options: &[&str]| {
        let deploy = ["deploy", "cloudflare", "--yes", "--name", SERVICE];
        let arguments: Vec<&OsStr> = deploy.iter().chain(options).map(OsStr::new).collect();
        setup.run_aside(&arguments, &environment).await
    };
    let said = again(&[]).await?;
    if !said.contains("first-secret  AWS problems need --aws-account") {
        fail!("The deployment does not say what it cannot run: {said}");
    }
    let place = setup.home.path().to_string_lossy();
    for role in ROLES {
        let catalog = platform
            .files
            .join(script(role))
            .join("modules/catalog.txt");
        if std::fs::read_to_string(catalog)
            .map_err(io)?
            .contains(&*place)
        {
            fail!("The service knows where the operator keeps the problems.");
        }
    }
    // Another computer does not have them. They do not go away without a word.
    let refused = again(&["--standard-problems-only"]).await;
    let told = refused.err().map(|told| told.to_string());
    let told = told.unwrap_or_default();
    if !told.contains(BATTLE) || !told.contains("--allow-fewer-problems") {
        fail!("Problems went away without a word: {told}");
    }
    let service = Service::workers(setup, workerd, platform, rows.to_owned(), None, "own")?;
    let _running = service.start().await?;
    let site = service.enter(&service.create("own").await?).await?;
    let read = async |path: &str| site.organize("GET", path, Value::Null).await;
    let offered = read("/api/host/catalog").await?;
    let own = offered["items"].as_array().into_iter().flatten();
    let own = own.filter(|problem| problem["registered"] == true);
    let own: Vec<&Value> = own.map(|problem| &problem["problemId"]).collect();
    expect("  organizers find it", &json!(own), &json!([BATTLE]))?;
    let left_out = offered["leftOut"].as_array().into_iter().flatten();
    let mut left_out = left_out.filter(|problem| problem["problemId"] == "first-secret");
    let lacks = left_out.next().map(|problem| &problem["lacks"]);
    expect(
        "  and what the other one needs",
        &json!(lacks),
        &json!("account"),
    )?;
    let told = read("/api/host/catalog/sources").await?;
    expect("  no browser adds more", &told["canAdd"], &json!(false))?;
    let sources = told["sources"].as_array().into_iter().flatten();
    let folders = sources.filter(|source| source["kind"] == "folder");
    let folders: Vec<&Value> = folders.map(|source| &source["location"]).collect();
    expect(
        "  its folder",
        &json!(folders),
        &json!(["my-aws-problems", "my-problems"]),
    )
}

/// Plays one script in this process and inside a Worker, each on a database of its own.
async fn decide_alike(
    setup: &Setup,
    servers: &Servers,
    workerd: &Path,
    output: &Path,
) -> Result<()> {
    println!("native and Worker");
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
        modules(output, "admin", "parity.js")?,
        quoted(admin.to_string()),
        quoted(participant.to_string()),
        quoted(&*worker.address),
    );
    std::fs::write(&configuration, text).map_err(io)?;
    let arguments = ["serve".as_ref(), configuration.as_os_str()];
    let _running = Running::start(setup, workerd, &arguments)?;
    listening(port).await?;
    let catalog = std::fs::read_to_string(output.join(script("admin")).join("modules/catalog.txt"))
        .map_err(io)?;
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

/// The executable's own Simulator, as a server that the service is told of.
async fn simulate(setup: &Setup) -> Result<(Running, SimulatorSettings)> {
    let (port, data) = (free_port()?, setup.home.path().join("simulator"));
    let given = port.to_string();
    let arguments = ["simulator", "--port", &given, "--data"].map(AsRef::as_ref);
    let arguments = [&arguments[..], &[data.as_os_str()]].concat();
    let running = Running::start(setup, &setup.binary, &arguments)?;
    listening(port).await?;
    let token = SimulatorToken::File(data.join("simulator-token"));
    let endpoint = format!("http://127.0.0.1:{port}");
    let settings = SimulatorSettings::new(&endpoint, token, "ap-northeast-1", true)?;
    Ok((running, settings))
}

pub async fn compete(setup: &Setup, servers: &Servers) -> Result<()> {
    let simulator = match setup.simulator {
        true => Some(simulate(setup).await?),
        false => None,
    };
    let settings = simulator.as_ref().map(|(_, settings)| settings);
    let done = hold(setup, servers, settings).await;
    if done.is_err() {
        let workerd = servers.workerd.as_ref().unwrap_or(&setup.binary);
        for server in servers.sqld.iter().chain([workerd]) {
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
    if let Some(time) = setup.load {
        return carry(setup, servers, time).await;
    }
    let database = Database::start(setup, servers, "rows").await?;
    let seats = PRACTICE_SEATS.to_string();
    let options = [
        "--practice-battle",
        BATTLE,
        "--practice-seats",
        &seats,
        "--practice-minutes",
        "5",
        "--other-clouds",
    ];
    let company = Company::start().await?;
    let Some(workerd) = &servers.workerd else {
        return hold_process(setup, servers, &database, &company, simulator, &options).await;
    };
    let platform = Cloudflare::start(setup.home.path().join("service")).await?;
    platform.keep_rows_at(&database.address);
    // What the operator names, if it is not D1.
    let named = servers.sqld.as_ref().map(|_| &*database.address);
    deploy(setup, &platform, named, &options).await?;
    let first = platform.script(&script("admin"))?.metadata;
    if simulator.is_some() {
        // It stands in for the AWS accounts that the deployment itself cannot enter.
        simulated_problems(setup, &platform).await?;
    }
    let service = Service::workers(
        setup,
        workerd,
        &platform,
        database.address.clone(),
        simulator,
        "service",
    )?;
    tokio::select! {
        done = play(&service, &company, simulator.is_some(), &[]) => done?,
        failed = service.fire() => failed?,
    }
    if servers.sqld.is_some() {
        decide_alike(setup, servers, workerd, &platform.files).await?;
    }
    println!("deployed again, and removed");
    let guarded = [
        // Without --other-clouds one of the samples goes.
        "--allow-fewer-problems",
        "--require-identity",
        "--access-team",
        "company",
        "--access-admin",
        "tag",
    ];
    deploy(setup, &platform, named, &guarded).await?;
    for (role, access) in [
        ("admin", json!({ "team": "company", "audience": "tag" })),
        ("participant", Value::Null),
    ] {
        let metadata = platform.script(&script(role))?.metadata;
        let bindings = metadata["bindings"].as_array().into_iter().flatten();
        let mut bindings = bindings.filter(|binding| binding["name"] == "DEPLOYMENT");
        let told = bindings.next().map(|binding| binding["json"].clone());
        let told = told.unwrap_or_default();
        if told["identityRequired"] != true || told["access"] != access {
            fail!("{role} is not protected: {told}");
        }
    }
    match deploy(setup, &platform, named, &[]).await {
        Err(error) if error.to_string().contains("--drop-protection") => {}
        other => fail!("The protection was dropped without a word: {other:?}"),
    }
    deploy(setup, &platform, named, &["--drop-protection"]).await?;
    own_problems(setup, workerd, &platform, (&database.address, named)).await?;
    for role in ROLES {
        let again = platform.script(&script(role))?.metadata;
        let key = |metadata: &Value| {
            let bindings = metadata["bindings"].as_array().into_iter().flatten();
            let mut keys = bindings.filter(|binding| binding["name"] == "MASTER_KEY");
            keys.next().map(|key| key["text"].clone())
        };
        if key(&first).is_none() || key(&first) != key(&again) {
            fail!("The service lost its key.");
        }
    }
    // A deployment that means the other kind of database would leave everything behind.
    let (other, expected) = match named {
        Some(address) => (None, format!("keeps its data at {address}")),
        None => (Some(&*database.address), "keeps its data in D1".to_owned()),
    };
    match deploy(setup, &platform, other, &[]).await {
        Err(error) if error.to_string().contains(&expected) => {}
        other => fail!("The service would have lost its rows: {other:?}"),
    }
    let mut environment = platform::environment(&platform.address);
    if let Some(address) = named {
        // Without its address a command could only mean a database that the service does not use.
        let arguments = ["cloud", "history", "--name", SERVICE].map(OsStr::new);
        match setup.run_aside(&arguments, &environment).await {
            Err(error) if error.to_string().contains(&expected) => {}
            other => fail!("A command took another database than the service: {other:?}"),
        }
        environment.push(("TURSO_DATABASE_URL", address));
        let arguments = ["cloud", "deploy", "--yes", "--name", "another"].map(OsStr::new);
        match setup.run_aside(&arguments, &environment).await {
            Err(error) if error.to_string().contains("a service with another key") => {}
            other => fail!("Another service took the database: {other:?}"),
        }
    }
    let arguments = ["cloud", "remove", "--name", SERVICE, "--yes"].map(OsStr::new);
    setup.run_aside(&arguments, &environment).await?;
    // The scripts are gone, but the database still contains the organizers.
    let again = [
        "deploy",
        "cloudflare",
        "--yes",
        "--name",
        SERVICE,
        "--catalog",
        SAMPLES,
    ]
    .map(OsStr::new);
    let said = setup.run_aside(&again, &environment).await?;
    check_organizations(&said, "cloudflare")?;
    let reset = ["reset", "cloudflare", "--name", SERVICE].map(OsStr::new);
    let mut terminal = Terminal::open(setup, &reset, &environment)?;
    terminal.cancel_selection().await?;
    setup.run_aside(&arguments, &environment).await?;
    if !platform.scripts().is_empty() {
        fail!("{:?} are still deployed.", platform.scripts());
    }
    Ok(())
}

/// Where the executable keeps the key of a service.
fn key_file(setup: &Setup, service: &str) -> PathBuf {
    let directory = setup.home.path().join(".local/share/tenkacloud/cloud");
    directory.join(format!("{service}.key"))
}

/// Has the executable create or find the key of a service, and reads it from its file.
async fn keep_key(setup: &Setup, service: &str, database: &str) -> Result<String> {
    let arguments = ["cloud", "key", "--name", service].map(OsStr::new);
    let environment = [("TURSO_DATABASE_URL", database)];
    let said = setup.run_aside(&arguments, &environment).await?;
    let file = key_file(setup, service);
    let key = std::fs::read_to_string(&file).map_err(io)?;
    if said.contains(key.trim()) || !said.contains(&*file.to_string_lossy()) {
        fail!("The key is shown, or its place is not: {said}");
    }
    Ok(key)
}

/// Copies a directory with all that is in it.
fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(io)?;
    for entry in std::fs::read_dir(from).map_err(io)? {
        let (from, to) = entry
            .map(|it| (it.path(), to.join(it.file_name())))
            .map_err(io)?;
        if from.is_dir() {
            copy(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(io)?;
        }
    }
    Ok(())
}

/// Has the authors change a problem again and again, and the operator deploy each time, while
/// `event` goes on with the problem that it was made with.
async fn improve(
    service: &Service<'_>,
    amazon: &Amazon,
    options: &[&str],
    site: &Site,
    event: &Event,
) -> Result<()> {
    println!("changed problems are deployed while an event goes on");
    let shown = event.problem(site, 0).await?;
    let panel = event.play(site, 0, "/me", Value::Null).await?;
    let panel = panel["problemCatalog"].to_string();
    let panel = panel.find("/assets/problems/").and_then(|at| {
        let end = at + panel[at..].find('"')?;
        Some(panel[at..end].to_owned())
    });
    let Some(panel) = panel else {
        fail!("{} shows no panel.", event.problem);
    };
    let catalog = service.setup.home.path().join("improved");
    let samples = Path::new(SAMPLES);
    copy(&samples.with_extension(""), &catalog.join("samples"))?;
    let sources = catalog.join("samples.json");
    std::fs::copy(samples, &sources).map_err(io)?;
    let metadata = catalog
        .join("samples/battles")
        .join(BATTLE)
        .join("metadata.json");
    let sources = sources.to_string_lossy();
    for (name, editions) in [
        ("first change", 2),
        ("second change", 3),
        ("third change", 3),
    ] {
        let text = std::fs::read_to_string(&metadata).map_err(io)?;
        let mut problem: Value = serde_json::from_str(&text)?;
        problem["name"] = json!(name);
        std::fs::write(&metadata, problem.to_string()).map_err(io)?;
        let deploy = ["deploy", "--catalog", &*sources];
        service
            .in_its_account(&[&deploy[..], options].concat())
            .await?;
        let offered = site
            .organize("GET", "/api/host/catalog", Value::Null)
            .await?;
        let mut offered = offered["items"].as_array().into_iter().flatten();
        let offered = offered.find(|problem| problem["problemId"] == BATTLE);
        let offered = offered.map(|problem| &problem["name"]);
        expect("  new events play", &json!(offered), &json!(name))?;
        let kept = event.problem(site, 0).await?;
        expect("  the event still plays", &kept["name"], &shown["name"])?;
        let (status, _) = exchange(&site.participant, "", "GET", &panel, Value::Null).await?;
        expect("  and shows its panel", &json!(status), &json!(200))?;
        // The new one, the one before it, which events could still get while the new one was on its
        // way, and that of this event.
        expect("  editions", &json!(amazon.editions()?), &json!(editions))?;
    }
    Ok(())
}

/// Has an alarm close the function's addresses, and the operator open and delete them.
async fn close(service: &Service<'_>, options: &[&str]) -> Result<()> {
    println!("closed by an alarm, deployed again, and removed");
    let Host::Function(amazon) = &service.host else {
        fail!("The service is no function.");
    };
    let answers = async |status: u16| {
        for origin in [&service.admin, &service.participant] {
            let (answer, _) = exchange(origin, "", "GET", "/healthz", Value::Null).await?;
            expect("  it answers", &json!(answer), &json!(status))?;
        }
        Ok::<_, Fault>(())
    };
    let alarm = |state: &str| json!({ "source": "aws.cloudwatch", "alarmData": { "state": { "value": state } } });
    amazon.pool.invoke(alarm("OK")).await?;
    answers(200).await?;
    amazon.alarm();
    amazon.pool.invoke(alarm("ALARM")).await?;
    answers(429).await?;
    // Another number of people alone does not open what costs too much.
    let fewer = [options, &["--people", "50"]].concat();
    match service.deploy_function(&fewer).await {
        Err(told) if told.to_string().contains("stay closed") => answers(429).await?,
        other => fail!("The deployment does not say that it stays closed: {other:?}"),
    }
    // Another machine of the operator has not got the key.
    let key = key_file(service.setup, SERVICE);
    let kept = std::fs::read(&key).map_err(io)?;
    std::fs::remove_file(&key).map_err(io)?;
    let dearer = [options, &["--dollars", "20"]].concat();
    let repeated = service.deploy_function(&dearer).await?;
    check_organizations(&repeated, "aws")?;
    answers(200).await?;
    if std::fs::read(&key).map_err(io)? != kept {
        fail!("The service has another key on another machine.");
    }
    // Nothing else is different this time, and yet no process keeps the former token.
    let same = [&["deploy", "--catalog", SAMPLES], &*dearer].concat();
    service.with_token(Some("another-token"), &same).await?;
    answers(200).await?;
    if !amazon.told("another-token") {
        fail!("The function goes on with a token that the operator has replaced.");
    }
    let less = service.in_its_account(&["deploy", "--catalog", "nowhere"]);
    if less.await.is_ok() {
        fail!("A catalog that is nowhere was deployed.");
    }
    answers(200).await?;
    amazon.break_off();
    service.deploy_function(&dearer).await?;
    answers(200).await?;
    service.in_its_account(&["remove"]).await?;
    amazon.pool.check()?;
    amazon.is_empty()
}

async fn hold_process(
    setup: &Setup,
    servers: &Servers,
    database: &Database,
    company: &Company,
    simulator: Option<&SimulatorSettings>,
    options: &[&str],
) -> Result<()> {
    let address = &database.address;
    if servers.function {
        let service = Service::function(setup, address.clone(), simulator, options).await?;
        tokio::select! {
            done = play(&service, company, simulator.is_some(), options) => done?,
            failed = service.fire() => failed?,
        }
        return close(&service, options).await;
    }
    let key = keep_key(setup, SERVICE, address).await?;
    let service = Service::process(setup, address.clone(), simulator, options)?;
    play(&service, company, simulator.is_some(), options).await?;
    println!("with a key from a store of secrets, and with another one");
    let ports = [free_port()?.to_string(), free_port()?.to_string()];
    for (number, stored) in [&*key, &"another".repeat(7)].into_iter().enumerate() {
        let port = &ports[number];
        let origin = format!("http://127.0.0.1:{port}");
        let environment = [
            ("TURSO_DATABASE_URL", &**address),
            ("TENKACLOUD_SERVICE_KEY", stored),
            ("TENKACLOUD_ADMIN_ORIGIN", "https://admin.example"),
            ("TENKACLOUD_PARTICIPANT_ORIGIN", &origin),
            ("TENKACLOUD_ROLE", "participant"),
            ("PORT", port),
        ];
        let arguments = ["cloud", "serve"].map(OsStr::new);
        let mut running = Running::start_with(setup, &setup.binary, &arguments, &environment)?;
        let answered = answers(&mut running, &origin, "/healthz").await;
        if answered.is_ok() != (number == 0) {
            fail!("The service with key {number} answered {answered:?}.");
        }
    }
    let again = keep_key(setup, "another", address).await;
    match again {
        Err(error) if error.to_string().contains("a service with another key") => Ok(()),
        other => fail!("Another service took the database: {other:?}"),
    }
}

async fn play(
    service: &Service<'_>,
    company: &Company,
    simulated: bool,
    options: &[&str],
) -> Result<()> {
    let key = service.create(ORGANIZATION).await?;
    let neighbor = service.create(NEIGHBOR).await?;
    let owner = company.create(service.setup, SERVICE, &service.operator);
    let owner = owner.await?;
    let running = service.start().await?;
    println!("service ready");
    practice(&service.participant, PRACTICE_SEATS).await?;
    for foreign in ["nobody", NEIGHBOR] {
        let foreign = key.replacen(ORGANIZATION, foreign, 1);
        refused(&service.admin, &foreign).await?;
    }
    members::meet(
        company,
        &owner,
        &service.admin,
        &service.participant,
        BATTLE,
    )
    .await?;
    let neighbor = service.enter(&neighbor).await?;
    let site = service.enter(&key).await?;
    let mut events = vec![battle(&site).await?];
    rematch(&site, &events[0]).await?;
    if simulated {
        register(&site).await?;
        events.push(hello(&site).await?);
    }
    let mut scores = Vec::<Value>::new();
    for event in &events {
        hidden(event, &neighbor).await?;
        scores.push(event.problem(&site, 0).await?["score"].take());
    }
    connect(&site, &neighbor).await?;
    drop(running);
    let running = service.start().await?;
    println!("restarted, and moved out of the database and back");
    let site = relocate(service, &site, &key).await?;
    for (event, score) in events.iter().zip(&scores) {
        let kept = event.problem(&site, 0).await?;
        let what = format!("{} keeps its score", event.problem);
        expect(&what, &kept["score"], score)?;
    }
    let connection = site.organize("GET", CONNECTION, Value::Null).await?;
    expect(
        "its cloud connection",
        &connection["registered"],
        &json!(true),
    )?;
    site.organize("DELETE", CONNECTION, Value::Null).await?;
    if let Host::Function(amazon) = &service.host {
        improve(service, amazon, options, &site, &events[0]).await?;
        // Both the previous session and a fresh sign-in with the original key still work.
        site.events().await?;
        service.enter(&key).await?.events().await?;
    }
    println!("by its schedule alone");
    unattended(&site, SCHEDULE).await?;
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

/// Registers a team's own cloud account, of which the neighbor learns nothing.
async fn connect(site: &Site, neighbor: &Site) -> Result<()> {
    let account = json!({
        "azureTenantId": "tenant", "clientId": "client", "clientSecret": "kept apart",
        "subscriptionId": "subscription", "resourceGroup": "group",
    });
    site.organize("PUT", CONNECTION, account).await?;
    for (who, registered) in [(site, true), (neighbor, false)] {
        let told = who.organize("GET", CONNECTION, Value::Null).await?;
        let told_of_it =
            json!({ "provider": "azure", "teamSlug": "alpha", "registered": registered });
        expect("a cloud connection", &told, &told_of_it)?;
    }
    Ok(())
}

/// Takes the organization out of the database and back, while the service runs that knew it.
async fn relocate(service: &Service<'_>, site: &Site, key: &str) -> Result<Site> {
    let file = service.setup.home.path().join("organization");
    let file = file.to_str().unwrap_or_default();
    let run = async |arguments: &[&str]| {
        let arguments = arguments.iter().chain(service.operator.options());
        let arguments = arguments.map(OsStr::new).collect::<Vec<_>>();
        let environment = service.operator.environment();
        service.setup.run_aside(&arguments, &environment).await
    };
    let delete = ["cloud", "delete", "--organization", ORGANIZATION, "--yes"];
    match run(&delete).await {
        Err(error)
            if error
                .to_string()
                .contains("tear their environments down first") => {}
        other => fail!("An organization with running events was deleted: {other:?}"),
    }
    site.organize("GET", "/api/events", Value::Null).await?;
    let export = ["cloud", "export", "--organization", ORGANIZATION];
    run(&[&export[..], &["--output", file, "--close"]].concat()).await?;
    let (closed, _) = exchange(
        &site.admin,
        &site.organizer,
        "GET",
        "/api/events",
        Value::Null,
    )
    .await?;
    expect("a closed organization answers", &json!(closed), &json!(503))?;
    run(&[&delete[..], &["--moved"]].concat()).await?;
    run(&["cloud", "restore", "--input", file]).await?;
    let (gone, _) = exchange(
        &site.admin,
        &site.organizer,
        "GET",
        "/api/events",
        Value::Null,
    )
    .await?;
    expect("sessions stay behind:", &json!(gone), &json!(401))?;
    service.enter(key).await
}

/// 100 people at once: in 20 teams of one organization, then in 10 teams of each of two. The 50
/// people in between tell whether the two organizations slowed each other down.
async fn carry(setup: &Setup, servers: &Servers, time: Duration) -> Result<()> {
    let platform = Cloudflare::start(setup.home.path().join("service")).await?;
    let serve = async |address: &str, name: &str| {
        let address = address.to_owned();
        if let Some(workerd) = &servers.workerd {
            return Service::workers(setup, workerd, &platform, address, None, name);
        }
        if servers.function {
            return Service::function(setup, address, None, &[]).await;
        }
        keep_key(setup, SERVICE, &address).await?;
        Service::process(setup, address, None, &[])
    };
    let sizes: [(&[&str], usize); 3] = [(&["one"], 20), (&["alone"], 10), (&["left", "right"], 10)];
    for (organizations, teams) in sizes {
        println!("{teams} teams in each of {organizations:?}");
        let database = Database::start(setup, servers, organizations[0]).await?;
        let near = url::Url::parse(&database.address).map_err(io)?;
        let way = load::distant(near.port().unwrap_or_default()).await?;
        let address = format!("http://127.0.0.1:{}", way.port);
        platform.keep_rows_at(&database.address);
        if servers.workerd.is_some() && platform.scripts().is_empty() {
            let named = servers.sqld.as_ref().map(|_| &*address);
            deploy(setup, &platform, named, &[]).await?;
        }
        // The platform runs a service in as many processes as it likes. A function has them behind
        // one address, and with D1 all of the work is done by one.
        let processes = match servers.function || servers.sqld.is_none() {
            true => 1,
            false => PROCESSES,
        };
        let mut services = Vec::new();
        for index in 0..processes {
            let service = serve(&address, &format!("{}-{index}", organizations[0])).await?;
            services.push((service.start().await?, service));
        }
        let (_, first) = &services[0];
        let origins: Vec<String> = services
            .iter()
            .map(|(_, each)| each.participant.clone())
            .collect();
        let held = async {
            let mut matches = Vec::new();
            let mut sites = Vec::new();
            for organization in organizations {
                let site = first.enter(&first.create(organization).await?).await?;
                matches.push(load::Match::begin(&site, teams).await?);
                sites.push(site);
            }
            // Meanwhile events are prepared, started, ended and removed at their times.
            let scheduled = async {
                loop {
                    for site in &sites {
                        unattended(site, SCHEDULE).await?;
                    }
                }
            };
            let before = Usage::of(&services, &database, &way).await?;
            tokio::select! {
                played = load::hold(&matches, &origins, 5, time) => played?,
                failed = scheduled => return failed,
            }
            let after = Usage::of(&services, &database, &way).await?;
            after.print_since(before);
            for process in services.iter().flat_map(|(alive, _)| alive.processes()) {
                println!("  {:.0} MB of memory at most", load::peak_memory(process)?);
            }
            for (alive, _) in &services {
                if let Alive::Function(pool) = alive {
                    pool.check()?;
                    println!("  {} processes at most", pool.processes().0);
                }
            }
            Ok::<_, Fault>(())
        };
        tokio::select! {
            done = held => done?,
            failed = first.fire() => failed?,
        }
    }
    let database = Database::start(setup, servers, "rest").await?;
    let near = url::Url::parse(&database.address).map_err(io)?;
    let way = load::distant(near.port().unwrap_or_default()).await?;
    let address = format!("http://127.0.0.1:{}", way.port);
    platform.keep_rows_at(&database.address);
    rest(serve(&address, "rest").await?, &database, &way).await
}

/// What organizations cost in which nothing happens.
async fn rest(service: Service<'_>, database: &Database, way: &load::Way) -> Result<()> {
    const HOUR: usize = 60;
    let mut created = 0;
    let services = [(service.start().await?, service)];
    for organizations in [1, 10] {
        while created < organizations {
            created += 1;
            services[0].1.create(&format!("empty{created}")).await?;
        }
        let Host::Workers { schedule, .. } = &services[0].1.host else {
            tokio::time::sleep(SCHEDULE).await;
            let before = Usage::of(&services, database, way).await?;
            tokio::time::sleep(Duration::from_secs(60)).await;
            println!("{organizations} organizations at rest for a minute");
            Usage::of(&services, database, way)
                .await?
                .print_since(before);
            continue;
        };
        // What is new gets looked at once.
        fire_once(schedule).await?;
        let before = Usage::of(&services, database, way).await?;
        for _ in 0..HOUR {
            fire_once(schedule).await?;
        }
        println!("{organizations} organizations at rest for an hour");
        Usage::of(&services, database, way)
            .await?
            .print_since(before);
    }
    Ok(())
}
