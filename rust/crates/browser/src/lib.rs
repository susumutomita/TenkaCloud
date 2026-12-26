//! One problem of the catalog inside a web page, with nothing behind it.
//!
//! The problem, its deployment, the services of AWS and the code of its functions are those of the
//! executable. Only the clock, the randomness and the way to the Simulator are those of the page,
//! and everything ends with it.

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_cloud::{
    CloudFormation, Credentials, NewStack, RANDOM_PASSWORD, SimulatorApi, Stage, password,
};
use tenkacloud_core::engine::{SurfaceAnswer, SurfaceRequest};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::{same_digest, to_text, trim};
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_python::{INTERPRETER, LIBRARY, Means, Outcome, Program, Runtime};
use tenkacloud_simulator::{Ask, Forgetful, Runner, Simulator, Store};

/// Nobody listens there: every request stays in the page.
const ORIGIN: &str = "http://127.0.0.1:1";
const REGION: &str = "ap-northeast-1";
const TIMEOUT_MS: u64 = 60_000;

/// What functions get of the page.
#[derive(Clone, Copy)]
pub struct Clock {
    /// Nanoseconds since 1970.
    pub now: fn() -> u64,
    pub random: fn(&mut [u8]),
}

/// Runs functions right here. A page has nobody else who would have to wait for it.
struct Here {
    runtime: Runtime,
    clock: Clock,
}

#[async_trait(?Send)]
impl Runner for Here {
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Result<Outcome> {
        let means = Means {
            now: Box::new(self.clock.now),
            random: Box::new(self.clock.random),
        };
        self.runtime.call(&program, means, ask)
    }
}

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

/// What matters here of a problem's `metadata.json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    id: String,
    #[serde(default)]
    cfn_parameters: Map<String, Value>,
    exposed_ports: Vec<Port>,
    scoring: Scoring,
}

#[derive(Deserialize)]
struct Port {
    /// The output of the stack with the address of the page.
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scoring {
    flag_output_key: String,
}

/// A deployed problem whose stack serves a page.
pub struct Exercise {
    simulator: SimulatorApi,
    token: String,
    stage: Stage,
    answer: String,
}

impl Exercise {
    pub async fn open(
        platform: Rc<dyn Platform>,
        clock: Clock,
        metadata: &str,
        template: &str,
    ) -> Result<Self> {
        let metadata: Metadata = serde_json::from_str(metadata)?;
        let token = random_token(&*platform);
        let runner = Here {
            runtime: Runtime::new(INTERPRETER, LIBRARY)?,
            clock,
        };
        let store = Store::new(BTreeMap::new(), Box::new(Forgetful));
        let inside = Inside {
            platform: Rc::clone(&platform),
            simulator: Simulator::new(Rc::clone(&platform), token.clone(), store, Rc::new(runner)),
        };
        let simulator = SimulatorApi::new(ORIGIN, Rc::new(inside), Rc::clone(&platform))?;
        let credentials = Credentials {
            access_key_id: "TCSIMOPERATOR".to_owned(),
            secret_access_key: token.clone(),
            session_token: None,
            expiration: None,
        };
        let stacks = CloudFormation::fixed(simulator.services(), REGION.to_owned(), credentials);
        let name = format!("tc-{}-visitor", metadata.id);
        let mut parameters = vec![
            ("NamePrefix".to_owned(), name.clone()),
            ("TenkaCloudAccountId".to_owned(), "000000000000".to_owned()),
            ("ExternalId".to_owned(), random_token(&*platform)),
        ];
        for (key, value) in metadata.cfn_parameters {
            let value = match value.as_str() {
                Some(RANDOM_PASSWORD) => password(&*platform),
                _ => to_text(&value),
            };
            parameters.push((key, value));
        }
        let stack = NewStack {
            name: &name,
            template,
            parameters,
            tags: &[],
            token: &name,
        };
        stacks.create(stack).await?;
        let Some(stack) = stacks.describe(&name).await? else {
            fail!("The stack is gone.");
        };
        if stack.status != "CREATE_COMPLETE" {
            let reason = stack.reason.unwrap_or_default();
            fail!("The stack is {}. {reason}", stack.status);
        }
        let output = |name: &str| {
            let mut outputs = stack.outputs.iter();
            let output = outputs.find(|(key, _)| key == name);
            output.map(|(_, value)| value.as_str())
        };
        let page = metadata.exposed_ports.first();
        let page = page.and_then(|port| output(&port.name));
        let Some(answer) = output(&metadata.scoring.flag_output_key) else {
            fail!("The stack has no answer.");
        };
        Ok(Self {
            stage: Stage::parse(page, REGION)?,
            answer: answer.to_owned(),
            simulator,
            token,
        })
    }

    /// Asks the page of the problem.
    pub async fn ask(
        &self,
        method: &'static str,
        query: Option<String>,
        content_type: Option<String>,
        body: Vec<u8>,
    ) -> Result<SurfaceAnswer> {
        let request = SurfaceRequest {
            method,
            path: self.stage.path.clone(),
            query,
            content_type,
            body,
        };
        let asked = self
            .stage
            .ask(&self.simulator, &self.token, request, TIMEOUT_MS);
        asked.await
    }

    /// Whether this is what the problem asks for.
    pub fn solved_by(&self, submission: &str) -> bool {
        same_digest(trim(submission), &self.answer)
    }
}
