//! The whole competition host inside a web page: the services of both screens, their database, and
//! the cloud in which the problems run.
//!
//! The rules and every HTTP contract are those of a shared service on Cloudflare Workers. Here one
//! visitor has it alone, nothing leaves the page, and everything ends with it.

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::json;
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::db::SqlDatabase as _;
use tenkacloud_core::engine::Probe;
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_python::{Outcome, Program};
use tenkacloud_replica::{Answer, Remote, RemoteFault, Statement, create_organization};
use tenkacloud_simulator::{Ask, Forgetful, Runner, Simulator, Store};
use tenkacloud_sqlite::LocalDatabase;
use tenkacloud_worker::{Catalog, Machine, Service};

/// Nobody listens there: every request stays in the page.
pub const CLOUD: &str = "http://127.0.0.1:1";
const REGION: &str = "ap-northeast-1";
/// The only organization.
const VISITOR: &str = "visitor";
/// How long unfinished work is looked after at a time.
const SHIFT_MS: i64 = 25_000;

/// Which of the two screens asks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Organizer,
    Participant,
}

impl Screen {
    pub fn origin(self) -> &'static str {
        match self {
            Self::Organizer => "https://organizer.example",
            Self::Participant => "https://participant.example",
        }
    }
}

/// The worker loads the runtime on the first invocation, never when it opens the catalog.
struct Functions;

#[async_trait(?Send)]
impl Runner for Functions {
    #[cfg(target_arch = "wasm32")]
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Result<Outcome> {
        use tenkacloud_core::error::Fault;
        use wasm_bindgen::prelude::*;

        #[wasm_bindgen(inline_js = r#"
            export async function python() {
                const runtime = await import(new URL("./python/run.js", self.location.href));
                return runtime.load();
            }
        "#)]
        extern "C" {
            type Python;
            #[wasm_bindgen(catch)]
            async fn python() -> Result<Python, JsValue>;
            #[wasm_bindgen(method, catch)]
            fn call(
                this: &Python,
                code: Vec<u8>,
                event: Vec<u8>,
                settings: &str,
                ask: &ScopedClosure<dyn FnMut(String) -> String>,
            ) -> Result<String, JsValue>;
        }

        let failed = |error: JsValue| Fault::internal(format!("Could not run Python: {error:?}"));
        let python = python().await.map_err(failed)?;
        let settings = serde_json::to_string(&(
            program.handler,
            program.environment,
            program.context,
            program.timeout_seconds,
        ))?;
        // The borrow lasts only for this synchronous call. Each SDK request goes through
        // the Simulator's own checks with the role of the current function.
        let mut answer = |line: String| ask(&line);
        let callback = ScopedClosure::borrow_mut(&mut answer);
        let result = python.call(program.code, program.event, &settings, &callback);
        Ok(serde_json::from_str(&result.map_err(failed)?)?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn run(&self, _: Program, _: &mut Ask<'_>) -> Result<Outcome> {
        tenkacloud_core::fail!("The browser runtime needs a Web Worker.")
    }
}

/// The way to the cloud, which is in the page as well.
struct Inside {
    platform: Rc<dyn Platform>,
    simulator: Simulator,
}

#[async_trait(?Send)]
impl Transport for Inside {
    async fn send(&self, request: Request) -> Result<Response> {
        Ok(self.simulator.handle(&request).await)
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.platform.sleep(milliseconds)
    }
}

/// The longest value that SQLite keeps.
const LARGEST: usize = 1_000_000_000;

/// The database that a shared service would reach over the network.
struct InPage(LocalDatabase);

impl InPage {
    fn transaction(&self, statements: &[Statement]) -> Result<Answer> {
        self.0.exec("BEGIN")?;
        let rows = statements.iter();
        let rows = rows.map(|each| self.0.query(&each.sql, &each.values));
        let answer = rows.collect::<Result<Answer>>();
        self.0
            .exec(if answer.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
        answer
    }
}

#[async_trait(?Send)]
impl Remote for InPage {
    fn largest(&self) -> usize {
        LARGEST
    }

    async fn batch_or(
        &self,
        statements: Vec<Statement>,
        otherwise: Vec<Statement>,
    ) -> std::result::Result<Answer, RemoteFault> {
        self.transaction(&statements).map_err(|error| {
            let instead = self.transaction(&otherwise).unwrap_or_default();
            RemoteFault::Refused(error.to_string(), instead)
        })
    }
}

pub struct Host {
    #[cfg(target_arch = "wasm32")]
    operator: String,
    organizer: Service,
    participant: Service,
    platform: Rc<dyn Platform>,
    cloud: Rc<dyn Transport>,
}

impl Host {
    /// `probe` asks what teams run outside of the simulated cloud. In a page nobody does.
    pub async fn open(
        platform: Rc<dyn Platform>,
        plugins: Rc<dyn PluginLoader>,
        probe: Rc<dyn Probe>,
        catalog: Catalog,
    ) -> Result<Self> {
        Self::open_for_page(platform, plugins, probe, catalog, false).await
    }

    /// A preview uses the same in-page host and database, without pre-creating a competition.
    pub async fn open_for_page(
        platform: Rc<dyn Platform>,
        plugins: Rc<dyn PluginLoader>,
        probe: Rc<dyn Probe>,
        catalog: Catalog,
        preview: bool,
    ) -> Result<Self> {
        let token = random_token(&*platform);
        let store = Store::new(BTreeMap::new(), Box::new(Forgetful));
        let functions = Rc::new(Functions);
        let simulator = Simulator::new(Rc::clone(&platform), token.clone(), store, functions);
        let cloud: Rc<dyn Transport> = Rc::new(Inside {
            platform: Rc::clone(&platform),
            simulator,
        });
        let machine = Machine {
            remote: Rc::new(InPage(LocalDatabase::memory()?)),
            platform: Rc::clone(&platform),
            transport: Rc::clone(&cloud),
        };
        create_organization(&*machine.remote, VISITOR).await?;
        let key = random_token(&*platform);
        let service = |role: &str, screen: Screen| {
            let mut deployment: tenkacloud_worker::Deployment = serde_json::from_value(json!({
                "role": role,
                "origin": screen.origin(),
                "participantOrigin": match screen {
                    Screen::Organizer => Some(Screen::Participant.origin()),
                    Screen::Participant => None,
                },
                "masterKey": key,
                "simulator": { "endpoint": CLOUD, "token": token, "region": REGION, "browserOnly": true },
            }))?;
            deployment.local_play = preview;
            let probe = Rc::clone(&probe);
            Service::new(
                machine.clone(),
                Rc::clone(&plugins),
                Box::new(move || Rc::clone(&probe)),
                deployment,
                catalog.clone(),
            )
        };
        Ok(Self {
            organizer: service("admin", Screen::Organizer)?,
            participant: service("participant", Screen::Participant)?,
            #[cfg(target_arch = "wasm32")]
            operator: token,
            platform,
            cloud,
        })
    }

    /// With this key the visitor signs in as the organizer.
    pub async fn organizer_key(&self) -> Result<String> {
        let organization = self.organizer.organization(VISITOR).await?;
        organization
            .run(async |host| host.rotate_organizer_key())
            .await
    }

    /// What answers the requests of a screen.
    pub fn service(&self, screen: Screen) -> &Service {
        match screen {
            Screen::Organizer => &self.organizer,
            Screen::Participant => &self.participant,
        }
    }

    /// A request to the simulated AWS, such as one of its console.
    pub async fn cloud(&self, request: Request) -> Result<Response> {
        self.cloud.send(request).await
    }

    /// Does what was accepted and is not finished: deployments, scoring, the clock of the event.
    pub async fn attend(&self) -> Result<()> {
        let until = self.platform.now() + SHIFT_MS;
        self.organizer.attend(VISITOR, until).await
    }
}
