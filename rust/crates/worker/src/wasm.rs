//! The service inside a Worker. `worker.js` is the other half: it owns every object of the
//! platform, and this side only sees the few members of it that are declared here. A host inside a
//! web page shares the platform, the plugins and the way requests come in.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::future::LocalBoxFuture;
use hmac::{Hmac, KeyInit as _, Mac};
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::front::Head;
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{fail, js};
use tenkacloud_https::message::{Chunks, Request, Response, Transport};
use tenkacloud_replica::{D1, Door, Remote, RemoteFault, Turso, d1_fault};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::organization::Machine;
use crate::probe::PublicProbe;
use crate::service::{Body, Catalog, Deployment, Reply, Service};

#[wasm_bindgen]
extern "C" {
    /// What the platform does for this service.
    pub type Port;
    #[wasm_bindgen(method)]
    fn now(this: &Port) -> f64;
    #[wasm_bindgen(method)]
    fn random(this: &Port, length: u32) -> Vec<u8>;
    #[wasm_bindgen(method)]
    fn log(this: &Port, message: &str);
    #[wasm_bindgen(method)]
    fn sleep(this: &Port, milliseconds: f64) -> Promise;
    /// Resolves to an [`Incoming`].
    #[wasm_bindgen(method, catch)]
    fn send(
        this: &Port,
        method: &str,
        url: &str,
        headers: Vec<String>,
        body: Vec<u8>,
    ) -> std::result::Result<Promise, JsValue>;
    /// Resolves to the rows of each statement of a batch in D1. Both are JSON, as [`Door`] says.
    #[wasm_bindgen(method, catch)]
    fn batch(this: &Port, statements: &str) -> std::result::Result<Promise, JsValue>;
    /// The hooks of the Battle plugin with this digest, or nothing if it was not deployed.
    #[wasm_bindgen(method, catch)]
    fn plugin(this: &Port, digest: &str) -> std::result::Result<Option<Object>, JsValue>;

    /// An answer whose body is still being received.
    pub type Incoming;
    #[wasm_bindgen(method, getter)]
    fn status(this: &Incoming) -> u16;
    #[wasm_bindgen(method, getter)]
    fn headers(this: &Incoming) -> Vec<String>;
    /// Resolves to the next part, or to nothing at the end.
    #[wasm_bindgen(method)]
    fn next(this: &Incoming) -> Promise;
    #[wasm_bindgen(method)]
    fn cancel(this: &Incoming);

    /// A request that somebody sent to this service.
    pub type Exchange;
    #[wasm_bindgen(method, getter)]
    fn method(this: &Exchange) -> String;
    #[wasm_bindgen(method, getter)]
    fn target(this: &Exchange) -> String;
    #[wasm_bindgen(method, getter)]
    fn headers(this: &Exchange) -> Vec<String>;
    #[wasm_bindgen(method, getter)]
    fn remote(this: &Exchange) -> String;
    /// Resolves to the body, or to nothing if it has more than so many bytes.
    #[wasm_bindgen(method)]
    fn body(this: &Exchange, limit: u32) -> Promise;
}

fn text_of(error: &JsValue) -> String {
    let message = error.dyn_ref::<js_sys::Error>().map(js_sys::Error::message);
    message
        .map(String::from)
        .or_else(|| error.as_string())
        .unwrap_or_else(|| "unknown error".to_owned())
}

fn failed(error: &JsValue) -> Fault {
    Fault::internal(format!("The request failed: {}", text_of(error)))
}

pub struct WorkerPlatform(pub Rc<Port>);

impl Platform for WorkerPlatform {
    fn now(&self) -> i64 {
        self.0.now() as i64
    }
    fn random(&self, out: &mut [u8]) {
        let length = u32::try_from(out.len()).unwrap_or(u32::MAX);
        out.copy_from_slice(&self.0.random(length));
    }
    fn log(&self, message: &str) {
        self.0.log(message);
    }
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {
        // Every organization has a platform of its own for that; nothing outlives a request.
        self.0.log("A task without an organization was dropped.");
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        let slept = JsFuture::from(self.0.sleep(milliseconds as f64));
        Box::pin(async move {
            // A timer does not fail.
            let _ = slept.await;
        })
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        // This service publishes no ports, so none is taken.
        Box::pin(async { true })
    }
}

struct Live(Incoming);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[async_trait(?Send)]
impl Chunks for Live {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        let part = JsFuture::from(self.0.next()).await;
        let part = part.map_err(|error| failed(&error))?;
        let part = part.dyn_ref::<Uint8Array>().map(Uint8Array::to_vec);
        Ok(part.map(Bytes::from))
    }
}

struct FetchTransport(Rc<Port>);

#[async_trait(?Send)]
impl Transport for FetchTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        let headers = request.headers.into_iter();
        let headers = headers.flat_map(|(name, value)| [name, value]).collect();
        let url = request.url.as_str();
        let sent = self.0.send(request.method, url, headers, request.body);
        let answer = JsFuture::from(sent.map_err(|error| failed(&error))?).await;
        let answer = answer.map_err(|error| failed(&error))?;
        let answer: Incoming = answer.unchecked_into();
        let headers = answer.headers();
        let response = Response::live(answer.status(), Live(answer));
        let pairs = headers.as_chunks::<2>().0.iter();
        Ok(pairs.fold(response, |response, pair| {
            response.header(&pair[0], &pair[1])
        }))
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        WorkerPlatform(Rc::clone(&self.0)).sleep(milliseconds)
    }
}

/// The database that is bound to this Worker.
struct Bound(Rc<Port>);

#[async_trait(?Send)]
impl Door for Bound {
    async fn send(&self, batch: Vec<Value>) -> Result<Vec<Value>, RemoteFault> {
        let asked = self.0.batch(&Value::Array(batch).to_string());
        let answer = match asked {
            Ok(asked) => JsFuture::from(asked).await,
            Err(error) => Err(error),
        };
        let answer = answer.map_err(|error| {
            let fault = d1_fault(&text_of(&error));
            // Whoever asked only hears that there was no answer. The operator needs the reason: it
            // can be that the account has used up what it may read or write in a day.
            if let RemoteFault::Unknown(reason) = &fault {
                report(&format!("D1 did not answer: {reason}"));
            }
            fault
        })?;
        let answer = answer.as_string().unwrap_or_default();
        serde_json::from_str(&answer).map_err(|error| RemoteFault::Unknown(error.to_string()))
    }
}

pub struct DeployedPlugins {
    port: Rc<Port>,
    loaded: RefCell<HashMap<String, Rc<DeployedPlugin>>>,
}

impl DeployedPlugins {
    pub fn new(port: Rc<Port>) -> Self {
        Self {
            port,
            loaded: RefCell::default(),
        }
    }
}

impl PluginLoader for DeployedPlugins {
    fn load(&self, definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        let Some(digest) = definition.member("digest")?.as_str() else {
            fail!("Invalid pinned coordination bundle.");
        };
        if let Some(plugin) = self.loaded.borrow().get(digest) {
            return Ok(Rc::clone(plugin) as Rc<dyn HostPlugin>);
        }
        let hooks = self.port.plugin(digest);
        let Some(hooks) = hooks.map_err(|error| plugin_failure(&error))? else {
            // A Worker cannot run code that was not deployed with it.
            return Err(refuse_as(
                503,
                "This Battle's version is not deployed. Deploy the service again with its catalog.",
                "battle_not_deployed",
            ));
        };
        let read = |name: &str| Reflect::get(&hooks, &name.into()).ok();
        let flag = |name: &str| read(name).and_then(|value| value.as_bool()) == Some(true);
        let Some(version) = read("version").and_then(|value| value.as_f64()) else {
            fail!("Invalid coordination schema contract.");
        };
        let plugin = Rc::new(DeployedPlugin {
            version: version as i64,
            ticks: flag("ticks"),
            migrates: flag("migrates"),
            hooks,
        });
        self.loaded
            .borrow_mut()
            .insert(digest.to_owned(), Rc::clone(&plugin));
        Ok(plugin)
    }
}

fn plugin_failure(error: &JsValue) -> Fault {
    Fault::internal(text_of(error))
}

/// The answers are those of the embedded engine of the local host, see `tenkacloud-battle`.
struct DeployedPlugin {
    version: i64,
    ticks: bool,
    migrates: bool,
    hooks: Object,
}

impl DeployedPlugin {
    /// The hook's JSON result, or `None` for `undefined`.
    fn call(&self, hook: &str, arguments: &[JsValue]) -> Result<Option<Value>> {
        let function = Reflect::get(&self.hooks, &hook.into())
            .ok()
            .and_then(|hook| hook.dyn_into::<Function>().ok());
        let Some(function) = function else {
            fail!("Coordination plugin has no {hook}.");
        };
        let result = function
            .apply(&self.hooks, &arguments.iter().collect::<Array>())
            .map_err(|error| plugin_failure(&error))?;
        let json = js_sys::JSON::stringify(&result).map_err(|error| plugin_failure(&error))?;
        // `undefined` has no JSON, whatever the declared type says.
        let Some(json) = JsValue::from(json).as_string() else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&json)?))
    }
    fn answer(&self, hook: &str, arguments: &[JsValue]) -> Result<Value> {
        match self.call(hook, arguments)? {
            Some(value) => Ok(value),
            None => fail!("Coordination plugin returned nothing from {hook}."),
        }
    }
}

fn parsed(value: &Value) -> Result<JsValue> {
    js_sys::JSON::parse(&value.to_string()).map_err(|error| plugin_failure(&error))
}

impl HostPlugin for DeployedPlugin {
    fn state_schema_version(&self) -> i64 {
        self.version
    }
    fn ticks_on_request(&self) -> bool {
        self.ticks
    }
    fn initial_state(&self, context: &Value) -> Result<Value> {
        self.answer("initialState", &[parsed(context)?])
    }
    fn tick(&self, state: &Value, elapsed_ms: i64, timing: Option<&Value>) -> Result<Value> {
        let timing = timing.map_or(Ok(JsValue::UNDEFINED), parsed)?;
        self.answer(
            "tick",
            &[parsed(state)?, (elapsed_ms as f64).into(), timing],
        )
    }
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let arguments = [parsed(state)?, team_id.into(), parsed(operation)?];
        let mut answer = self.answer("dispatch", &arguments)?;
        if let Some(reason) = answer["rejection"].as_str() {
            return Ok(Err(reason.to_owned()));
        }
        match answer.get_mut("state") {
            Some(state) => Ok(Ok(state.take())),
            None => fail!("Coordination plugin returned nothing from applyOp."),
        }
    }
    fn project_for_team(&self, state: &Value, team_id: &str) -> Result<Value> {
        self.answer("projectForTeam", &[parsed(state)?, team_id.into()])
    }
    fn team_scores(&self, state: &Value) -> Result<Option<serde_json::Map<String, Value>>> {
        match self.call("teamScores", &[parsed(state)?])? {
            None => Ok(None),
            Some(Value::Object(scores)) => Ok(Some(scores)),
            Some(_) => fail!("Plugin returned an invalid score."),
        }
    }
    fn migrate_state(&self, state: &Value, from_version: i64) -> Result<Option<Value>> {
        if !self.migrates {
            return Ok(None);
        }
        let arguments = [parsed(state)?, (from_version as f64).into()];
        self.answer("migrateState", &arguments).map(Some)
    }
}

/// SHA-256 of the chunks, or HMAC-SHA-256 when a key is given, for `engine.js`.
#[wasm_bindgen]
pub fn sha256(chunks: Vec<String>, key: Option<String>, hex: bool) -> JsValue {
    let digest = match key {
        None => {
            let mut hash = Sha256::new();
            chunks.iter().for_each(|chunk| hash.update(chunk));
            hash.finalize()
        }
        Some(key) => {
            // Every length of key is allowed.
            let Ok(mut hash) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else {
                return JsValue::UNDEFINED;
            };
            chunks
                .iter()
                .for_each(|chunk| Mac::update(&mut hash, chunk.as_bytes()));
            hash.finalize().into_bytes()
        }
    };
    if hex {
        js::hex(&digest).into()
    } else {
        Uint8Array::from(digest.as_slice()).into()
    }
}

/// The order of the local host's `localeCompare`, for `engine.js`.
#[wasm_bindgen]
pub fn compare(left: &str, right: &str) -> i32 {
    js::locale_compare(left, right) as i32
}

/// Where the shared database is, if it is not bound to this Worker.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Address {
    url: String,
    #[serde(default)]
    token: Option<String>,
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn report(message: &str);
}

thread_local! {
    static STOPPED: Cell<bool> = const { Cell::new(false) };
}

/// Says a fault of the rules, and remembers it.
pub fn report_faults() {
    std::panic::set_hook(Box::new(|fault| {
        STOPPED.set(true);
        report(&format!("The rules stopped: {fault}"));
    }));
}

/// Whether the rules ended with a fault. Nothing in this process may be used after that.
#[wasm_bindgen]
pub fn stopped() -> bool {
    STOPPED.get()
}

/// One isolate's service.
#[wasm_bindgen(js_name = Service)]
pub struct WorkerService(Rc<Service>);

/// What `worker.js` makes a `Response` of.
#[wasm_bindgen(getter_with_clone)]
pub struct Answer {
    pub status: u16,
    /// Names and values in turn.
    pub headers: Vec<String>,
    pub text: Option<String>,
    /// The built file that is the body.
    pub file: Option<String>,
    pub guessed: bool,
    pub waiting: Option<String>,
}

pub fn head(exchange: &Exchange) -> Result<Head> {
    let mut headers = HeaderMap::new();
    for pair in exchange.headers().as_chunks::<2>().0 {
        let name = HeaderName::from_bytes(pair[0].as_bytes());
        let value = HeaderValue::from_str(&pair[1]);
        let (Ok(name), Ok(value)) = (name, value) else {
            return Err(refuse(400, "Malformed request header."));
        };
        headers.append(name, value);
    }
    let method = Method::from_bytes(exchange.method().as_bytes());
    Ok(Head {
        method: method.map_err(|_| refuse(400, "Malformed request method."))?,
        target: exchange.target(),
        headers,
    })
}

pub fn thrown(fault: &Fault) -> JsValue {
    js_sys::Error::new(&fault.to_string()).into()
}

pub async fn body(exchange: &Exchange, limit: usize) -> Result<Vec<u8>> {
    let limit = u32::try_from(limit).unwrap_or(u32::MAX);
    let body = JsFuture::from(exchange.body(limit)).await;
    let body = body.map_err(|_| refuse(400, "The request body was interrupted."))?;
    match body.dyn_ref::<Uint8Array>() {
        Some(body) => Ok(body.to_vec()),
        None => Err(refuse(413, "Request body is too large.")),
    }
}

/// Never fails: a request that cannot be served has an answer that says so.
pub async fn answer(service: &Service, exchange: &Exchange) -> Answer {
    let read = async |limit| {
        let body = body(exchange, limit).await?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    };
    let reply = match head(exchange) {
        Ok(head) => service.answer(&head, &exchange.remote(), read).await,
        Err(error) => Reply::refused(&error),
    };
    let headers = reply.headers.iter();
    let headers = headers.flat_map(|(name, value)| {
        let value = String::from_utf8_lossy(value.as_bytes());
        [name.as_str().to_owned(), value.into_owned()]
    });
    let (text, file) = match reply.body {
        Body::Text(text) => (Some(text), None),
        Body::File(file) => (None, Some(file)),
    };
    Answer {
        status: reply.status,
        headers: headers.collect(),
        text,
        file,
        guessed: reply.guessed,
        waiting: reply.waiting,
    }
}

#[wasm_bindgen(js_class = Service)]
impl WorkerService {
    /// `deployment`, `database` and `catalog` are JSON. Without a `database` it is D1.
    #[wasm_bindgen(constructor)]
    pub fn new(
        port: Port,
        deployment: &str,
        database: Option<String>,
        catalog: &str,
    ) -> std::result::Result<Self, JsValue> {
        report_faults();
        let create = || {
            let port = Rc::new(port);
            let transport = Rc::new(FetchTransport(Rc::clone(&port)));
            // Quoting the reason could quote a secret.
            let invalid = |_| Fault::internal("The service's settings are invalid.");
            let deployment: Deployment = serde_json::from_str(deployment).map_err(invalid)?;
            let catalog: Catalog = serde_json::from_str(catalog)?;
            let clock = Rc::clone(&transport) as Rc<dyn Transport>;
            let remote: Rc<dyn Remote> = match database {
                None => Rc::new(D1::new(Bound(Rc::clone(&port)), clock)),
                Some(address) => {
                    let Address { url, token } = serde_json::from_str(&address).map_err(invalid)?;
                    Rc::new(Turso::new(clock, &url, token.as_deref())?)
                }
            };
            let machine = Machine {
                remote,
                platform: Rc::new(WorkerPlatform(Rc::clone(&port))),
                transport,
            };
            let (asked, clock) = (Rc::clone(&machine.transport), Rc::clone(&machine.platform));
            let plugins = Rc::new(DeployedPlugins::new(port));
            let probe = move || PublicProbe::new(Rc::clone(&asked), Rc::clone(&clock));
            let probes = Box::new(move || Rc::new(probe()) as _);
            Service::new(machine, plugins, probes, deployment, catalog)
        };
        create()
            .map(|service| Self(Rc::new(service)))
            .map_err(|fault: Fault| thrown(&fault))
    }

    pub async fn answer(&self, exchange: Exchange) -> Answer {
        answer(&self.0, &exchange).await
    }

    pub async fn waiting(&self) -> std::result::Result<Vec<String>, JsValue> {
        self.0.waiting().await.map_err(|fault| thrown(&fault))
    }

    pub async fn attend(
        &self,
        organization: String,
        until: f64,
    ) -> std::result::Result<(), JsValue> {
        let attended = self.0.attend(&organization, until as i64).await;
        attended.map_err(|fault| thrown(&fault))
    }
}
