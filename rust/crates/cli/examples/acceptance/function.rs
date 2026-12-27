//! AWS Lambda and API Gateway as far as the service uses them: each process answers one event at a
//! time, stands still between two of them, and gets another one next to it when all are busy.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_host::http::transport::{
    Handler, Reply, Request, Server, bind, handler, json_reply, reply,
};
use tokio::sync::{Notify, oneshot};

use crate::amazon::APIS;
use crate::io;
use crate::shared::Running;

/// What the template sets, and what API Gateway itself waits for.
const TIMEOUT: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(30);
/// How many processes the operator allows at once.
const CONCURRENCY: usize = 50;
/// API Gateway takes requests, and Lambda answers, of this many bytes.
const LARGEST_REQUEST: usize = 10 * 1024 * 1024;
const LARGEST_ANSWER: usize = 6 * 1024 * 1024;

struct Event {
    id: usize,
    body: Value,
    answered: oneshot::Sender<Result<Value>>,
}

/// One process, and the server that hands it its events.
struct Instance {
    running: Running,
    waiting: Rc<RefCell<VecDeque<Event>>>,
    arrived: Rc<Notify>,
    _server: Server,
    _temporary: TempDir,
}

impl Instance {
    fn signal(&self, signal: Signal) -> Result<()> {
        let pid = i32::try_from(self.running.0.id())
            .ok()
            .and_then(Pid::from_raw);
        let Some(pid) = pid else {
            fail!("The process has no number.");
        };
        kill_process(pid, signal).map_err(io)
    }
}

/// What the platform would charge for.
#[derive(Clone, Copy, Default)]
pub struct Billed {
    pub invocations: usize,
    pub milliseconds: f64,
    /// The bytes of the answers, without their headers.
    pub sent: usize,
}

pub struct Pool {
    home: PathBuf,
    code: RefCell<(PathBuf, Vec<(String, String)>)>,
    /// What the function is told here beside what its template says.
    more: RefCell<Vec<(String, String)>>,
    rates: RefCell<BTreeMap<String, u64>>,
    /// They answer for as long as this lives. Each keeps this alive, too: a test ends with them.
    apis: RefCell<Vec<Server>>,
    instances: RefCell<BTreeMap<usize, Rc<Instance>>>,
    /// Those that ask for an event, the latest used one last.
    idle: RefCell<Vec<usize>>,
    count: Cell<usize>,
    most: Cell<usize>,
    billed: Cell<Billed>,
    /// The files of the function, and when each of them last changed in any way.
    files: RefCell<BTreeMap<PathBuf, (i64, i64)>>,
    /// Why something here would not have worked on the platform.
    refused: RefCell<Option<String>>,
}

/// `directory` with everything below it.
fn states(directory: &Path) -> Result<BTreeMap<PathBuf, (i64, i64)>> {
    let state = std::fs::symlink_metadata(directory).map_err(io)?;
    let mut states = BTreeMap::new();
    states.insert(directory.to_owned(), (state.ctime(), state.ctime_nsec()));
    if state.is_dir() {
        for entry in std::fs::read_dir(directory).map_err(io)? {
            states.extend(self::states(&entry.map_err(io)?.path())?);
        }
    }
    Ok(states)
}

fn now() -> u128 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map(|now| now.as_millis()).unwrap_or_default()
}

fn empty(status: u16) -> Reply {
    reply(status, &[], "")
}

impl Pool {
    /// The two APIs, without a function behind them yet.
    pub async fn start(home: &Path, ports: [u16; 2]) -> Result<Rc<Self>> {
        let pool = Rc::new(Self {
            home: home.to_owned(),
            code: RefCell::default(),
            more: RefCell::default(),
            rates: RefCell::default(),
            apis: RefCell::default(),
            instances: RefCell::default(),
            idle: RefCell::default(),
            count: Cell::default(),
            most: Cell::default(),
            billed: Cell::default(),
            files: RefCell::default(),
            refused: RefCell::default(),
        });
        for (id, port) in APIS.into_iter().zip(ports) {
            let (listener, _) = bind("127.0.0.1", port).await.map_err(io)?;
            let server = Server::start_balanced(listener, pool.gateway(id, port));
            pool.apis.borrow_mut().push(server);
        }
        Ok(pool)
    }

    /// Replaces the function by `executable` with these variables.
    pub fn deploy(&self, executable: PathBuf, mut variables: Vec<(String, String)>) -> Result<()> {
        self.end();
        variables.extend(self.more.borrow().iter().cloned());
        if let Some(directory) = executable.parent() {
            *self.files.borrow_mut() = states(directory)?;
        }
        *self.code.borrow_mut() = (executable, variables);
        Ok(())
    }

    /// Tells the function these variables too, from now on and with every later deployment.
    pub fn tell(&self, variables: Vec<(String, String)>) {
        self.end();
        self.code.borrow_mut().1.extend(variables.iter().cloned());
        self.more.borrow_mut().extend(variables);
    }

    /// How many requests an API takes each second.
    pub fn limit(&self, api: &str, rate: u64) {
        self.rates.borrow_mut().insert(api.to_owned(), rate);
    }

    /// Ends every process without a warning, as the platform does.
    pub fn end(&self) {
        self.idle.borrow_mut().clear();
        self.instances.borrow_mut().clear();
    }

    /// Fails if anything happened that the platform would not have allowed.
    pub fn check(&self) -> Result<()> {
        if let Some(directory) = self.code.borrow().0.parent() {
            // The platform mounts them where nobody can write, not even another mode.
            let files = self.files.borrow();
            for (file, state) in states(directory)? {
                if files.get(&file) != Some(&state) {
                    fail!("The function changed {}.", file.display());
                }
            }
        }
        match self.refused.borrow_mut().take() {
            Some(reason) => fail!("{reason}"),
            None => Ok(()),
        }
    }

    pub fn billed(&self) -> Billed {
        self.billed.get()
    }

    /// The most processes that ran at once, and what each of the present ones is known by.
    pub fn processes(&self) -> (usize, Vec<u32>) {
        let instances = self.instances.borrow();
        let ids = instances.values().map(|each| each.running.0.id());
        (self.most.get(), ids.collect())
    }

    fn refuse(&self, reason: String) {
        self.refused.borrow_mut().get_or_insert(reason);
    }

    /// Starts a process, which asks for its first event when it is ready.
    async fn grow(self: &Rc<Self>) -> Result<usize> {
        let number = self.count.get();
        self.count.set(number + 1);
        let (waiting, arrived) = (
            Rc::<RefCell<VecDeque<Event>>>::default(),
            Rc::new(Notify::new()),
        );
        let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
        let served = Rc::new(Handed {
            pool: Rc::clone(self),
            number,
            waiting: Rc::clone(&waiting),
            arrived: Rc::clone(&arrived),
            current: RefCell::default(),
        });
        let server = Server::start_patient(
            listener,
            handler(move |request| Rc::clone(&served).answer(request)),
        );
        let address = address.to_string();
        let code = self.code.borrow();
        let mut environment: Vec<(&str, &str)> = code
            .1
            .iter()
            .map(|(name, value)| (&**name, &**value))
            .collect();
        // No process sees what another one wrote.
        let temporary = tempfile::tempdir_in(&self.home).map_err(io)?;
        let place = temporary.path().to_string_lossy();
        environment.extend([("AWS_LAMBDA_RUNTIME_API", &*address), ("TMPDIR", &*place)]);
        let instance = Instance {
            running: Running::spawn(&self.home, &code.0, &[], &environment)?,
            waiting,
            arrived,
            _server: server,
            _temporary: temporary,
        };
        let mut instances = self.instances.borrow_mut();
        instances.insert(number, Rc::new(instance));
        self.most.set(self.most.get().max(instances.len()));
        Ok(number)
    }

    /// Hands one event to a process that is free, or to a new one, and waits for its answer.
    pub async fn invoke(self: &Rc<Self>, body: Value) -> Result<Value> {
        let free = self.idle.borrow_mut().pop();
        let number = match free {
            Some(number) => number,
            None if self.instances.borrow().len() >= CONCURRENCY => {
                fail!("Every process that is allowed is busy.")
            }
            None => match self.grow().await {
                Ok(number) => number,
                Err(error) => {
                    self.refuse(format!("No other process started: {error}"));
                    return Err(error);
                }
            },
        };
        let instance = self.instances.borrow().get(&number).cloned();
        let Some(instance) = instance else {
            fail!("The process has ended.");
        };
        let (answered, answer) = oneshot::channel();
        let billed = self.billed.get();
        self.billed.set(Billed {
            invocations: billed.invocations + 1,
            ..billed
        });
        instance.waiting.borrow_mut().push_back(Event {
            id: billed.invocations,
            body,
            answered,
        });
        if free.is_some() {
            instance.signal(Signal::CONT)?;
        }
        instance.arrived.notify_one();
        drop(instance);
        match tokio::time::timeout(TIMEOUT, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => fail!("The process ended before it answered."),
            Err(_) => {
                self.refuse("An event was not answered within the function's time.".into());
                fail!("The function took too long.")
            }
        }
    }

    /// One HTTP API without a path of its own, in the format 2.0.
    fn gateway(self: &Rc<Self>, id: &'static str, port: u16) -> Handler {
        let pool = Rc::clone(self);
        handler(move |mut request: Request| {
            let pool = Rc::clone(&pool);
            async move {
                // Only what was closed takes one request each second. Nothing else gets near its limit.
                if pool.rates.borrow().get(id).is_none_or(|rate| *rate < 2) {
                    let told = json!({ "message": "Too Many Requests" });
                    return Ok(json_reply(429, &told));
                }
                let event = event(&mut request, port).await?;
                let asked = tokio::time::timeout(PATIENCE, pool.invoke(event)).await;
                if let Ok(Ok(answer)) = &asked {
                    let billed = pool.billed.get();
                    let sent = answer["body"].as_str().map_or(0, str::len);
                    pool.billed.set(Billed {
                        sent: billed.sent + sent,
                        ..billed
                    });
                }
                let answer = match asked {
                    Ok(Ok(answer)) => answer,
                    // What API Gateway says for a function that fails or takes too long.
                    Ok(Err(_)) => return Ok(empty(500)),
                    Err(_) => return Ok(empty(503)),
                };
                match given(&answer) {
                    Ok(reply) => Ok(reply),
                    Err(error) => {
                        pool.refuse(error.to_string());
                        Ok(empty(500))
                    }
                }
            }
        })
    }
}

/// The server of one process.
struct Handed {
    pool: Rc<Pool>,
    number: usize,
    waiting: Rc<RefCell<VecDeque<Event>>>,
    arrived: Rc<Notify>,
    /// The event at hand, and since when.
    current: RefCell<Option<(Event, u128)>>,
}

/// An event of which only the end is awaited, because its answer has gone out.
fn ended(id: usize) -> Event {
    Event {
        id,
        body: Value::Null,
        answered: oneshot::channel().0,
    }
}

impl Handed {
    async fn answer(self: Rc<Self>, mut request: Request) -> Result<Reply> {
        let path = request.target.strip_prefix("/2018-06-01/runtime/");
        let path = path.unwrap_or_default().to_owned();
        if path == "invocation/next" {
            return self.next().await;
        }
        let body = request.body(2 * LARGEST_ANSWER, "too large").await?;
        if path == "init/error" {
            self.pool.refuse(format!(
                "The function did not start: {}",
                String::from_utf8_lossy(&body)
            ));
            // Nobody answers what waits here.
            self.waiting.borrow_mut().clear();
            self.pool.instances.borrow_mut().remove(&self.number);
            return Ok(empty(202));
        }
        let current = self.current.borrow_mut().take();
        let Some((event, since)) = current else {
            return Ok(empty(400));
        };
        let what = path.strip_prefix(&format!("invocation/{}/", event.id));
        let answer = match what {
            Some("response") if body.len() <= LARGEST_ANSWER => {
                serde_json::from_slice(&body).map_err(Fault::from)
            }
            Some("response") => {
                let reason = format!("An answer of {} bytes is too large.", body.len());
                self.pool.refuse(reason.clone());
                Err(Fault::internal(reason))
            }
            _ => Err(Fault::internal(String::from_utf8_lossy(&body))),
        };
        *self.current.borrow_mut() = Some((ended(event.id), since));
        // Whoever asked may have gone.
        let _ = event.answered.send(answer);
        Ok(empty(202))
    }

    async fn next(&self) -> Result<Reply> {
        let done = self.current.borrow_mut().take();
        if let Some((_, since)) = done {
            let taken = now().saturating_sub(since);
            if taken > TIMEOUT.as_millis() {
                self.pool
                    .refuse(format!("An event took {taken} ms, longer than it may."));
            }
            let billed = self.pool.billed.get();
            self.pool.billed.set(Billed {
                milliseconds: billed.milliseconds + taken as f64,
                ..billed
            });
        }
        if self.waiting.borrow().is_empty() {
            let instance = self.pool.instances.borrow().get(&self.number).cloned();
            if let Some(instance) = instance {
                instance.signal(Signal::STOP)?;
                self.pool.idle.borrow_mut().push(self.number);
            }
        }
        loop {
            let event = self.waiting.borrow_mut().pop_front();
            if let Some(event) = event {
                let body = event.body.to_string();
                let deadline = (now() + TIMEOUT.as_millis()).to_string();
                let mut answer = reply(200, &[], body);
                for (name, value) in [
                    ("lambda-runtime-aws-request-id", event.id.to_string()),
                    ("lambda-runtime-deadline-ms", deadline),
                ] {
                    let value = value.parse().map_err(io)?;
                    answer.headers_mut().insert(name, value);
                }
                *self.current.borrow_mut() = Some((event, now()));
                return Ok(answer);
            }
            self.arrived.notified().await;
        }
    }
}

async fn event(request: &mut Request, port: u16) -> Result<Value> {
    let body = request.body(LARGEST_REQUEST, "too large").await?;
    let (path, query) = match request.target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (&*request.target, ""),
    };
    let mut headers = Map::new();
    let mut cookies = Vec::new();
    for name in request.headers.keys() {
        let values = request.headers.get_all(name).iter();
        let values: Vec<&str> = values.filter_map(|value| value.to_str().ok()).collect();
        if name == "cookie" {
            cookies.extend(values.iter().flat_map(|value| value.split("; ")));
        } else {
            headers.insert(name.to_string(), values.join(",").into());
        }
    }
    let text = std::str::from_utf8(&body).ok();
    Ok(json!({
        "version": "2.0",
        "routeKey": "$default",
        "rawPath": path,
        "rawQueryString": query,
        "cookies": cookies,
        "headers": headers,
        "requestContext": {
            "domainName": format!("127.0.0.1:{port}"),
            "stage": "$default",
            "http": {
                "method": request.method.as_str(), "path": path, "protocol": "HTTP/1.1",
                "sourceIp": request.remote.ip().to_string(), "userAgent": "acceptance",
            },
        },
        "body": text.map_or_else(|| STANDARD.encode(&body), str::to_owned),
        "isBase64Encoded": text.is_none(),
    }))
}

/// What a browser gets of the function's answer.
fn given(answer: &Value) -> Result<Reply> {
    let invalid = || Fault::internal(format!("The function answered {answer}."));
    let status = answer["statusCode"]
        .as_u64()
        .and_then(|it| u16::try_from(it).ok());
    let body = answer["body"].as_str().unwrap_or_default();
    let body = match answer["isBase64Encoded"].as_bool() {
        Some(true) => STANDARD.decode(body).map_err(|_| invalid())?,
        _ => body.as_bytes().to_vec(),
    };
    let mut reply = reply(status.ok_or_else(invalid)?, &[], body);
    let headers = answer["headers"].as_object().into_iter().flatten();
    for (name, value) in headers {
        let name = hyper::header::HeaderName::try_from(name).map_err(io)?;
        let value = value.as_str().ok_or_else(invalid)?.parse().map_err(io)?;
        reply.headers_mut().insert(name, value);
    }
    for cookie in answer["cookies"].as_array().into_iter().flatten() {
        let cookie = cookie.as_str().ok_or_else(invalid)?.parse().map_err(io)?;
        reply.headers_mut().append("set-cookie", cookie);
    }
    Ok(reply)
}
