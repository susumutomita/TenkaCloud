//! One managed host per data directory: an exclusive lock, a private control endpoint and the
//! commands other terminals use through it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, IsTerminal, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use hyper::header::{AUTHORIZATION, HOST, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Uri};
use rustix::process::{Pid, test_kill_process};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tenkacloud_cloud::{Stop, Stopping};
use tenkacloud_core::db::{SqlDatabase, integer};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{encode_uri_component, same_digest, sha256_hex};
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_core::store::HostStore;
use tenkacloud_sqlite::LocalDatabase;
use tokio::sync::watch;

use crate::http::transport::{Reply, Request, Server, bind, handler, json_reply, reply};
use crate::http::upstream::fetch;
use crate::platform::LocalPlatform;
use crate::server::LocalHost;
use tenkacloud_files::{has_database_state, io_fault, prepare_database, private_directory};

const SESSION_FILE: &str = "local-session.json";
const DATABASE_FILE: &str = "hosting.sqlite";
const PROTOCOL: u32 = 2;
const DIRECTORY: HeaderName = HeaderName::from_static("x-tenkacloud-data-directory");
const LOCK: &str = "PRAGMA busy_timeout=0; PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE IF NOT EXISTS owner_lock(id INTEGER PRIMARY KEY); COMMIT;";

/// Where other commands find the running host of this data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protocol: Option<u32>,
    pid: i32,
    port: u16,
    token: String,
    session_id: String,
}

fn token_shaped(token: &str) -> bool {
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    token.len() == 43 && token.bytes().all(valid)
}

impl Session {
    fn read(path: &Path) -> Result<Option<Self>> {
        let stat = match path.symlink_metadata() {
            Ok(stat) => stat,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_fault(path, &error)),
        };
        let own = stat.uid() == rustix::process::getuid().as_raw();
        if !stat.is_file() || stat.nlink() != 1 || stat.mode() & 0o077 != 0 || !own {
            fail!("Refusing an unsafe local-session file.");
        }
        let raw = std::fs::read(path).map_err(|error| io_fault(path, &error))?;
        let session = serde_json::from_slice(&raw).ok().filter(|session: &Self| {
            session.pid > 0
                && session.port >= 1024
                && session.protocol.is_none_or(|protocol| protocol == PROTOCOL)
                && token_shaped(&session.token)
                && token_shaped(&session.session_id)
        });
        match session {
            Some(session) => Ok(Some(session)),
            None => fail!("The local-session file is malformed: {}", path.display()),
        }
    }

    /// A process owned by someone else is alive too.
    fn alive(&self) -> bool {
        let pid = Pid::from_raw(self.pid);
        pid.is_some_and(|pid| test_kill_process(pid) != Err(rustix::io::Errno::SRCH))
    }

    /// Only dead-owner launcher metadata is replaced. Event and runtime files are untouched.
    fn claim(&self, path: &Path) -> Result<()> {
        if let Some(prior) = Self::read(path)? {
            if prior.pid != self.pid && prior.alive() {
                fail!("This local host already has a live owner. Use tenkacloud down first.");
            }
            std::fs::remove_file(path).map_err(|error| io_fault(path, &error))?;
        }
        let mut options = OpenOptions::new();
        let file = options.write(true).create_new(true).mode(0o600).open(path);
        let written =
            file.and_then(|mut file| file.write_all(format!("{}\n", json!(self)).as_bytes()));
        written.map_err(|error| io_fault(path, &error))
    }

    fn release(path: &Path, session_id: &str) -> Result<()> {
        if Self::read(path)?.is_some_and(|session| session.session_id == session_id) {
            std::fs::remove_file(path).map_err(|error| io_fault(path, &error))?;
        }
        Ok(())
    }

    /// Never signals the recorded PID: it may now belong to an unrelated process.
    async fn command(
        &self,
        data: &str,
        path: &'static str,
        deadline: Duration,
    ) -> Result<(u16, Value)> {
        self.send(data, path, None, deadline).await
    }

    async fn send(
        &self,
        data: &str,
        path: &'static str,
        body: Option<Vec<u8>>,
        deadline: Duration,
    ) -> Result<(u16, Value)> {
        let header = |value: &str| {
            HeaderValue::from_str(value).map_err(|error| Fault::internal(error.to_string()))
        };
        let mut headers = HeaderMap::new();
        headers.insert(HOST, header(&format!("127.0.0.1:{}", self.port))?);
        headers.insert(AUTHORIZATION, header(&format!("Bearer {}", self.token))?);
        headers.insert(DIRECTORY, header(&encode_uri_component(data))?);
        let address = ([127, 0, 0, 1], self.port).into();
        let answer = fetch(
            address,
            Method::POST,
            Uri::from_static(path),
            headers,
            body,
            deadline,
        )
        .await?;
        let body = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
        Ok((answer.status, body))
    }

    /// Whether an answer came from the host this file describes.
    fn owns(&self, data: &str, answer: &Value) -> bool {
        answer["directory"] == data
            && answer["sessionId"]
                .as_str()
                .is_some_and(|id| same_secret(id, &self.session_id))
    }
}

fn same_secret(left: &str, right: &str) -> bool {
    same_digest(&sha256_hex(left), &sha256_hex(right))
}

/// Held by whoever may start a host on, or change, this data directory.
pub struct ControllerLock(LocalDatabase);

impl ControllerLock {
    pub fn acquire(directory: &Path) -> Result<Self> {
        let path = directory.join("local-launcher.sqlite");
        prepare_database(&path)?;
        let database = LocalDatabase::open(&path)?;
        match database.exec(LOCK) {
            Ok(()) => Ok(Self(database)),
            Err(error) => fail!(
                "Another tenkacloud command is using {}. Wait until it ends. If TenkaCloud runs in another terminal, stop it there with Ctrl+C, or run tenkacloud down. ({error})",
                directory.display()
            ),
        }
    }
    fn release(self) -> Result<()> {
        self.0.close()
    }
}

/// The private directory without links, and its text; `None` when it does not exist.
fn existing(directory: &Path) -> Result<Option<(PathBuf, String)>> {
    match directory.symlink_metadata() {
        Ok(_) => canonical(directory).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_fault(directory, &error)),
    }
}

fn canonical(directory: &Path) -> Result<(PathBuf, String)> {
    let path = private_directory(directory)?;
    let path = path
        .canonicalize()
        .map_err(|error| io_fault(&path, &error))?;
    match path.to_str() {
        Some(text) => Ok((path.clone(), text.to_owned())),
        None => fail!("The data directory must have a UTF-8 path."),
    }
}

/// Refuses a file that is not an existing host database of a known version.
pub fn assert_host_database(path: &Path) -> Result<()> {
    if !has_database_state(path)? {
        fail!("No existing local host database. Run tenkacloud start first.");
    }
    let database = LocalDatabase::open_read_only(path)?;
    let checked = (|| {
        let present = "SELECT 1 FROM sqlite_master WHERE name='host_schema'";
        if database.query(present, &[])?.is_empty() {
            fail!("This is not an existing TenkaCloud local-host database.");
        }
        let versions = database.query("SELECT version FROM host_schema", &[])?;
        match versions.as_slice() {
            [version] if (1..=5).contains(&integer(version, 0)?) => Ok(()),
            _ => fail!("Unsupported local-host database schema; no key was rotated."),
        }
    })();
    database.close()?;
    checked
}

/// The host that another terminal runs on this data directory.
pub struct Running {
    /// `None` while it is starting or stopping.
    pub organizer: Option<String>,
}

/// Asks the recorded host itself, because its PID may belong to another process by now. A host
/// that cannot answer still holds the [`ControllerLock`].
pub async fn running(directory: &Path) -> Result<Option<Running>> {
    let Some((data, name)) = existing(directory)? else {
        return Ok(None);
    };
    let session = Session::read(&data.join(SESSION_FILE))?.filter(Session::alive);
    let Some(session) = session.filter(|session| session.protocol.is_some()) else {
        return Ok(None);
    };
    let asked = session.command(&name, "/address", Duration::from_secs(5));
    Ok(match asked.await {
        Ok((_, answer)) if session.owns(&name, &answer) => Some(Running {
            organizer: answer["organizer"].as_str().map(str::to_owned),
        }),
        _ => None,
    })
}

/// Stops the host of this data directory and waits for it. Returns what to tell the organizer.
pub async fn stop(directory: &Path) -> Result<&'static str> {
    let idle = "No managed local host is running; event data is unchanged.";
    let Some((data, name)) = existing(directory)? else {
        return Ok(idle);
    };
    let path = data.join(SESSION_FILE);
    let Some(session) = Session::read(&path)? else {
        return Ok(idle);
    };
    if !session.alive() {
        let lock = ControllerLock::acquire(&data)?;
        let released = Session::release(&path, &session.session_id);
        lock.release()?;
        released?;
        return Ok(
            "The local controller is already stopped. Retained runtimes need recovery on the next start.",
        );
    }
    if session.protocol.is_none() {
        fail!(
            "This controller predates directory-bound commands. Stop its original terminal with Ctrl+C, then start again; no PID was signalled."
        );
    }
    let (status, answer) = session
        .command(&name, "/down", Duration::from_secs(60))
        .await?;
    if !session.owns(&name, &answer) {
        fail!("The shutdown endpoint does not belong to this local host; no PID was signalled.");
    }
    if status != 200 || answer["code"] != 0 {
        let detail = answer["error"]
            .as_str()
            .unwrap_or("Read the local terminal for details.");
        fail!("Local shutdown reported a failure. Retained data was not reset.\n{detail}");
    }
    Ok("Local host stopped. Event data and stopped Docker runtime data are retained.")
}

/// Local filesystem ownership authorizes recovery; neither a team key nor the old key does.
pub async fn reset_organizer_key(directory: &Path) -> Result<String> {
    let Some((data, name)) = existing(directory)? else {
        fail!("No existing local host state. Run tenkacloud start first.");
    };
    let database = data.join(DATABASE_FILE);
    if !has_database_state(&database)? {
        fail!("No existing local host database. Run tenkacloud start first.");
    }
    let running = Session::read(&data.join(SESSION_FILE))?.filter(Session::alive);
    if let Some(session) = running {
        if session.protocol.is_none() {
            fail!(
                "Stop the previous local host in its original terminal with Ctrl+C before organizer-key recovery. No key was rotated."
            );
        }
        let deadline = Duration::from_secs(10);
        let (status, answer) = session
            .command(&name, "/reset-organizer-key", deadline)
            .await?;
        let key = answer["key"].as_str().filter(|key| token_shaped(key));
        return match key {
            Some(key) if status == 200 && session.owns(&name, &answer) => Ok(key.to_owned()),
            _ => fail!("Could not confirm organizer-key rotation with this local host."),
        };
    }
    // Recovery must not initialize a different application's SQLite file.
    assert_host_database(&database)?;
    let lock = ControllerLock::acquire(&data)?;
    let rotated = rotate_stopped(&database);
    lock.release()?;
    rotated
}

fn rotate_stopped(path: &Path) -> Result<String> {
    prepare_database(path)?;
    let store = HostStore::open(Rc::new(LocalDatabase::open(path)?))?;
    let mut fresh = [0; 32];
    LocalPlatform.random(&mut fresh);
    let rotated = store.rotate_organizer_key(fresh);
    store.close()?;
    rotated
}

/// Refuses while the host runs, then keeps others from starting one during `work`.
pub async fn while_stopped<T>(
    directory: &Path,
    work: impl AsyncFnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let Some((data, _)) = existing(directory)? else {
        fail!("No existing local host state to clear.");
    };
    if Session::read(&data.join(SESSION_FILE))?.is_some_and(|session| session.alive()) {
        fail!(
            "The local host is running. Run tenkacloud down with the same --data directory before clearing history."
        );
    }
    let lock = ControllerLock::acquire(&data)?;
    let result = match assert_host_database(&data.join(DATABASE_FILE)) {
        Ok(()) => work(&data).await,
        Err(error) => Err(error),
    };
    lock.release()?;
    result
}

/// How a managed host ended: `None` is a clean stop.
type Outcome = Option<String>;

/// What the running host offers of its registered challenges.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    /// Those that this computer cannot run, with the reason.
    pub unplayable: BTreeMap<String, String>,
    /// All that the Simulator creates, if one of them asks it for more.
    pub resources: Vec<String>,
}

pub(crate) enum CatalogReload {
    Inactive,
    Applied(Offer),
    Rejected(String),
}

pub(crate) async fn reload_catalog(
    directory: &Path,
    finding: Option<String>,
) -> Result<CatalogReload> {
    let Some((data, name)) = existing(directory)? else {
        return Ok(CatalogReload::Inactive);
    };
    let Some(session) = Session::read(&data.join(SESSION_FILE))?.filter(Session::alive) else {
        return Ok(CatalogReload::Inactive);
    };
    if session.protocol.is_none() {
        return Ok(CatalogReload::Inactive);
    }
    let (status, answer) = session
        .send(
            &name,
            "/reload-catalog",
            finding.map(String::into_bytes),
            Duration::from_secs(60),
        )
        .await?;
    if !session.owns(&name, &answer) {
        fail!("Could not confirm the catalog change. Check the local host.");
    }
    match status {
        // A host of an earlier version says nothing about it.
        200 => Ok(CatalogReload::Applied(match answer.get("offer") {
            Some(offer) => Offer::deserialize(offer)?,
            None => Offer::default(),
        })),
        409 => Ok(CatalogReload::Inactive),
        422 => Ok(CatalogReload::Rejected(
            answer["error"]
                .as_str()
                .unwrap_or("Catalog rejected.")
                .to_owned(),
        )),
        413 => Ok(CatalogReload::Rejected("Catalog command too large.".into())),
        _ => fail!("Unexpected local catalog response ({status})."),
    }
}

type Reload = Rc<dyn Fn(String) -> LocalBoxFuture<'static, Result<Offer>>>;

struct Control {
    reload: RefCell<Option<Reload>>,
    token: String,
    session_id: String,
    directory: String,
    host: RefCell<Option<Rc<LocalHost>>>,
    stopping: Stopping,
    stop: Stop,
    ended: watch::Sender<Option<Outcome>>,
}

impl Control {
    async fn answer(&self, mut request: Request) -> Reply {
        let credential = format!("Bearer {}", self.token);
        let known = matches!(
            request.target.as_str(),
            "/down" | "/reset-organizer-key" | "/address" | "/reload-catalog"
        );
        let authorized = request
            .header(AUTHORIZATION)
            .is_some_and(|given| same_secret(given, &credential));
        if request.method != Method::POST || !known || !authorized {
            return reply(403, &[], "");
        }
        let own = json!({ "sessionId": self.session_id, "directory": self.directory });
        if request.header(DIRECTORY) != Some(&encode_uri_component(&self.directory)) {
            return json_reply(409, &own);
        }
        if request.target == "/reload-catalog" {
            let Ok(message) = request.text(64 * 1024).await else {
                return json_reply(413, &own);
            };
            let reload = self.reload.borrow().clone();
            let Some(reload) = reload.filter(|_| !self.stop.requested()) else {
                return json_reply(409, &own);
            };
            return match reload(message).await {
                Ok(offer) => {
                    let mut response = own;
                    response["offer"] = json!(offer);
                    json_reply(200, &response)
                }
                Err(error) => {
                    let mut response = own;
                    response["error"] = error.to_string().into();
                    json_reply(422, &response)
                }
            };
        }
        match request.target.as_str() {
            "/reset-organizer-key" => return self.rotated(own),
            "/address" => return self.address(own),
            _ => {}
        }
        self.stopping.stop();
        let mut ended = self.ended.subscribe();
        let outcome = ended.wait_for(Option::is_some).await;
        let failure = match outcome.as_deref() {
            Ok(Some(None)) => None,
            Ok(Some(Some(error))) => Some(error.clone()),
            Ok(None) | Err(_) => Some("Local host shutdown failed.".to_owned()),
        };
        let mut answer = own;
        answer["code"] = i32::from(failure.is_some()).into();
        let status = if failure.is_some() { 500 } else { 200 };
        if let Some(error) = failure {
            answer["error"] = error.into();
        }
        json_reply(status, &answer)
    }

    /// The host, unless it is still starting or already stopping.
    fn ready(&self) -> Option<Rc<LocalHost>> {
        let host = self.host.borrow().clone();
        host.filter(|_| !self.stop.requested())
    }

    fn address(&self, mut own: Value) -> Reply {
        let Some(host) = self.ready() else {
            return json_reply(503, &own);
        };
        own["organizer"] = host.admin_origin.clone().into();
        json_reply(200, &own)
    }

    fn rotated(&self, mut own: Value) -> Reply {
        let Some(host) = self.ready() else {
            return json_reply(503, &own);
        };
        match host.rotate_organizer_key() {
            Ok(key) => {
                own["key"] = key.into();
                json_reply(200, &own)
            }
            Err(_) => json_reply(500, &own),
        }
    }
}

/// What a managed host is given to run with.
pub struct Lifecycle {
    control: Rc<Control>,
}

impl Lifecycle {
    pub(crate) fn on_reload(
        &self,
        action: impl Fn(String) -> LocalBoxFuture<'static, Result<Offer>> + 'static,
    ) {
        self.control.reload.replace(Some(Rc::new(action)));
    }

    /// Requested by the organizer's terminal, a signal or another terminal.
    pub fn stop(&self) -> &Stop {
        &self.control.stop
    }
    /// The data directory, without links on the way to it. `ManagedSimulator` refuses those, and on
    /// macOS everything below `/tmp` and `/var` has one.
    pub fn directory(&self) -> &Path {
        Path::new(&self.control.directory)
    }
    /// Lets other terminals rotate the organizer key of this host.
    pub fn ready(&self, host: &Rc<LocalHost>) {
        *self.control.host.borrow_mut() = Some(Rc::clone(host));
    }
}

/// Stops on the first signal, or when the terminal closes. A second signal ends the process
/// without waiting.
fn stop_on_signals(control: &Rc<Control>) -> Result<tokio::task::JoinHandle<()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let fault = |error: std::io::Error| Fault::internal(format!("Cannot observe signals: {error}"));
    let mut interrupt = signal(SignalKind::interrupt()).map_err(fault)?;
    let mut terminate = signal(SignalKind::terminate()).map_err(fault)?;
    let mut hangup = signal(SignalKind::hangup()).map_err(fault)?;
    let control = Rc::clone(control);
    Ok(tokio::task::spawn_local(async move {
        let mut signalled = false;
        loop {
            let asked = tokio::select! {
                _ = interrupt.recv() => true,
                _ = terminate.recv() => true,
                _ = hangup.recv() => false,
            };
            if asked && signalled {
                std::process::exit(130);
            }
            signalled |= asked;
            control.stopping.stop();
        }
    }))
}

/// Resolves once this process is asked to end.
pub async fn stopped_by_signal() -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let fault = |error: std::io::Error| Fault::internal(format!("Cannot observe signals: {error}"));
    let mut interrupt = signal(SignalKind::interrupt()).map_err(fault)?;
    let mut terminate = signal(SignalKind::terminate()).map_err(fault)?;
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}

/// Runs `serve` as the only managed host of `directory`, reachable for the commands above.
pub async fn manage(
    directory: &Path,
    serve: impl AsyncFnOnce(&Lifecycle) -> Result<()>,
) -> Result<()> {
    rustix::process::umask(rustix::fs::Mode::RWXG | rustix::fs::Mode::RWXO);
    let (data, name) = canonical(directory)?;
    let bound = bind("127.0.0.1", 0).await;
    let (listener, address) =
        bound.map_err(|error| Fault::internal(format!("No local control address: {error}")))?;
    let (stopping, stop) = Stop::channel();
    let control = Rc::new(Control {
        reload: RefCell::default(),
        token: random_token(&LocalPlatform),
        session_id: random_token(&LocalPlatform),
        directory: name,
        host: RefCell::default(),
        stopping,
        stop,
        ended: watch::channel(None).0,
    });
    let session = Session {
        protocol: Some(PROTOCOL),
        pid: rustix::process::getpid().as_raw_nonzero().get(),
        port: address.port(),
        token: control.token.clone(),
        session_id: control.session_id.clone(),
    };
    let lock = ControllerLock::acquire(&data)?;
    let path = data.join(SESSION_FILE);
    let outcome = match session.claim(&path) {
        Ok(()) => {
            let signals = stop_on_signals(&control)?;
            let answering = Rc::clone(&control);
            let server = Server::start_patient(
                listener,
                handler(move |request| {
                    let control = Rc::clone(&answering);
                    async move { Ok(control.answer(request).await) }
                }),
            );
            let outcome = serve(&Lifecycle {
                control: Rc::clone(&control),
            })
            .await;
            control.host.borrow_mut().take();
            let failure = outcome.as_ref().err().map(Fault::to_string);
            control.ended.send_replace(Some(failure));
            // A waiting `down` gets its answer before the endpoint goes away.
            server.close().await;
            signals.abort();
            let released = Session::release(&path, &session.session_id);
            outcome.and(released)
        }
        Err(error) => Err(error),
    };
    lock.release()?;
    outcome
}

/// A private terminal. Secrets never go to redirected or captured output.
pub struct KeyDisplay {
    terminal: std::fs::File,
    /// Issues the next one.
    again: String,
}

impl KeyDisplay {
    pub fn open(again: String) -> Result<Self> {
        let refusal = format!(
            "Run {again} in an interactive terminal. Organizer keys and invitations are never written to redirected output."
        );
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            fail!("{refusal}");
        }
        let mut options = OpenOptions::new();
        let flags = rustix::fs::OFlags::NOCTTY.bits() as i32;
        match options.write(true).custom_flags(flags).open("/dev/tty") {
            Ok(terminal) if terminal.is_terminal() => Ok(Self { terminal, again }),
            Ok(_) => fail!("Organizer keys can only be displayed on an interactive terminal."),
            Err(_) => fail!("{refusal}"),
        }
    }
    pub(crate) fn write(&mut self, text: &str) -> Result<()> {
        self.terminal
            .write_all(text.as_bytes())
            .map_err(|error| io_fault(Path::new("/dev/tty"), &error))
    }
    pub fn show(&mut self, key: &str) -> Result<()> {
        self.write(&format!(
            "\nOrganizer key (shown once): {key}\nSave it privately. {} rotates it without deleting event data.\n",
            self.again
        ))
    }
    pub fn show_invitation(&mut self, code: &str, hours: i64) -> Result<()> {
        self.write(&format!(
            "\nInvitation of an owner (shown once): {code}\nIt makes one person an owner of the organization, within {hours} hours. Hand it over privately. {} issues another one.\n",
            self.again
        ))
    }
}
