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

/// Signs a participant's own viewer session in to the Simulator Console.
pub struct ConsoleIssuer {
    api: SimulatorApi,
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
        // Its Console opens a parameter of Systems Manager.
        let offered = handoff.iter().any(|service| service == "ssm-parameter");
        Ok(Self {
            console: offered.then(|| ConsoleIssuer { api: api.clone() }),
            resources: resources(&document),
            services: services(&document),
        })
    }
}

impl ConsoleIssuer {
    pub(crate) async fn issue(
        &self,
        credentials: &Credentials,
        parameter: &str,
        region: &str,
        assert_current: &AssertCurrent,
    ) -> Result<String> {
        assert_current()?;
        let now = self.api.platform.now();
        let live = credentials.expiration.is_some_and(|at| at > now);
        let below = parameter.strip_prefix('/');
        let named = below.is_some_and(|name| made_of(name, 1..=1010, "_.-/"));
        if !live || !named || !validate::region(region) {
            bail!(409, "not_ready" => "This Simulator Console target is not ready.");
        }
        let body = json!({ "ParameterName": parameter, "Region": region }).to_string();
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
