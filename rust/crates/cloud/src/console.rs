//! What the connected Simulator advertises, and its one-time participant Console sign-ins.

use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_core::bail;
use tenkacloud_core::engine::AssertCurrent;
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::js::parse_date;

use crate::aws::SimulatorApi;
use crate::sigv4::{Credentials, sign};
use crate::validate::{self, made_of};
use tenkacloud_https::message::{Request, within};

const TIMEOUT_MS: u64 = 4000;
const HANDOFF_LIFETIME_MS: i64 = 120_000;

/// What the Console opens with.
#[derive(Debug, Clone, Copy)]
pub enum ConsoleTarget<'a> {
    Parameter(&'a str),
    Instance(&'a str),
}

/// Signs a participant's own viewer session in to the Simulator Console.
pub struct ConsoleIssuer {
    api: SimulatorApi,
    /// It opens a parameter of Systems Manager.
    parameter: bool,
    /// It opens a server for Session Manager.
    pub instance: bool,
}

pub struct Capabilities {
    pub console: Option<ConsoleIssuer>,
    /// The types of resources that it can create. Empty on Simulators that do not say.
    pub resources: Vec<String>,
    /// The services that answer to a participant's own keys. Empty on Simulators that do not say.
    pub services: Vec<String>,
}

/// Services of the Simulator that it offers in one way or another.
#[derive(Deserialize)]
struct Offered {
    version: i64,
    services: Vec<String>,
}

/// An unknown or malformed advertisement counts as none: problems that need it stay hidden.
fn names(value: &Value) -> Vec<String> {
    Vec::deserialize(value).unwrap_or_default()
}

/// What CloudFormation creates there. TenkaCloudSimulator says it with what it says about each of
/// its services.
fn resources(document: &Value) -> Vec<String> {
    let own = &document["cloudFormation"];
    if own["version"] == 1 {
        return names(&own["resourceTypes"]);
    }
    names(&document["services"]["cloudformation"]["resourceTypes"])
}

fn services(document: &Value) -> Vec<String> {
    let native = Offered::deserialize(&document["nativeSdk"]).ok();
    let native = native.filter(|native| native.version == 1);
    native.map(|native| native.services).unwrap_or_default()
}

impl Capabilities {
    pub async fn read(api: &SimulatorApi, operator_token: &str) -> Result<Self> {
        let document = within(&*api.transport, TIMEOUT_MS, async {
            let request = Request::get(api.url("/_simulator/v1/capabilities")?)
                .header("x-simulator-token", operator_token);
            let response = api.send(request).await?;
            if !response.ok() {
                fail!("Simulator capability request failed.");
            }
            response.json(256 * 1024).await
        });
        let parse = |document: Value| -> Result<(Vec<String>, Value)> {
            if !document.is_object() {
                fail!("Simulator capabilities are not an object.")
            }
            let handoff = document.get("consoleHandoff");
            let handoff = handoff.map(Offered::deserialize).transpose()?;
            if handoff.as_ref().is_some_and(|handoff| handoff.version != 1) {
                fail!("Simulator Console handoff has another version.");
            }
            let services = handoff.map(|handoff| handoff.services).unwrap_or_default();
            Ok((services, document))
        };
        let (handoff, document) = document.await.and_then(parse).map_err(|_| {
            Fault::internal(
                "Could not verify Simulator Console capabilities. Check the local Simulator connection.",
            )
        })?;
        let offers = |name: &str| handoff.iter().any(|service| service == name);
        let (parameter, instance) = (offers("ssm-parameter"), offers("ec2-instance"));
        Ok(Self {
            console: (parameter || instance).then(|| ConsoleIssuer {
                api: api.clone(),
                parameter,
                instance,
            }),
            resources: resources(&document),
            services: services(&document),
        })
    }
}

impl ConsoleIssuer {
    /// The one retained target a handoff may name, when the Simulator offers it.
    fn body(&self, target: &ConsoleTarget<'_>, region: &str) -> Option<String> {
        let body = match target {
            ConsoleTarget::Instance(id) => {
                let valid = self.instance && validate::instance(id);
                valid.then(|| json!({ "InstanceId": id, "Region": region }))?
            }
            ConsoleTarget::Parameter(name) => {
                let valid = made_of(name.strip_prefix('/')?, 1..=1010, "_.-/");
                (self.parameter && valid)
                    .then(|| json!({ "ParameterName": name, "Region": region }))?
            }
        };
        validate::region(region).then(|| body.to_string())
    }

    pub(crate) async fn issue(
        &self,
        credentials: &Credentials,
        target: &ConsoleTarget<'_>,
        region: &str,
        assert_current: &AssertCurrent,
    ) -> Result<String> {
        assert_current()?;
        let now = self.api.platform.now();
        let live = credentials.expiration.is_some_and(|at| at > now);
        let Some(body) = self.body(target, region).filter(|_| live) else {
            bail!(409, "not_ready" => "This Simulator Console target is not ready.");
        };
        self.exchange(credentials, body, region, assert_current)
            .await
            .map_err(|fault| match fault {
                Fault::Host(_) => fault,
                _ => refuse_as(
                    502,
                    "Simulator Console sign-in could not be issued. Retry while the environment is running.",
                    "simulator_console_failed",
                ),
            })
    }

    /// Only the Simulator receives the participant's signed short-lived credentials.
    async fn exchange(
        &self,
        credentials: &Credentials,
        body: String,
        region: &str,
        assert_current: &AssertCurrent,
    ) -> Result<String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Issued {
            code: String,
            expires_at: String,
        }
        let request = Request::post(self.api.url("/_simulator/v1/console-handoffs")?, body)
            .header("content-type", "application/json");
        let request = sign(request, credentials, region, "sts", self.api.platform.now())?;
        assert_current()?;
        let issued = within(&*self.api.transport, TIMEOUT_MS, async {
            let response = self.api.send(request).await?;
            if !response.ok() {
                fail!("Simulator handoff request failed.");
            }
            response.json(4096).await
        })
        .await?;
        let issued: Issued = serde_json::from_value(issued)?;
        let now = self.api.platform.now();
        let valid = made_of(&issued.code, 32..=256, "_-")
            && parse_date(&issued.expires_at)
                .is_some_and(|expiry| expiry > now && expiry <= now + HANDOFF_LIFETIME_MS);
        if !valid {
            fail!("Simulator returned an invalid handoff.");
        }
        assert_current()?;
        Ok(format!(
            "{}/_simulator/login#handoff={}",
            self.api.origin(),
            issued.code
        ))
    }
}
