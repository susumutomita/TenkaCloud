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
    /// Empty on Simulators that do not say.
    pub native_services: Vec<String>,
}

#[derive(Deserialize)]
struct Handoff {
    version: i64,
    services: Vec<String>,
}

/// An unknown or malformed advertisement counts as none: problems that need it stay hidden.
fn native_services(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(|value| Handoff::deserialize(value).ok())
        .filter(|sdk| {
            sdk.version == 1
                && sdk.services.len() <= 32
                && sdk.services.iter().all(|name| {
                    made_of(name, 1..=32, "-") && !name.bytes().any(|b| b.is_ascii_uppercase())
                })
        })
        .map(|sdk| sdk.services)
        .unwrap_or_default()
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
        let parse = |document: Value| -> Result<(Vec<String>, Vec<String>)> {
            let Value::Object(document) = document else {
                fail!("Simulator capabilities are not an object.")
            };
            let handoff = document.get("consoleHandoff");
            let handoff = handoff.map(Handoff::deserialize).transpose()?;
            if handoff.as_ref().is_some_and(|handoff| handoff.version != 1) {
                fail!("Simulator Console handoff has another version.");
            }
            let services = handoff.map(|handoff| handoff.services).unwrap_or_default();
            Ok((services, native_services(document.get("nativeSdk"))))
        };
        let (handoff, native_services) = document.await.and_then(parse).map_err(|_| {
            Fault::internal(
                "Could not verify Simulator Console capabilities. Check the local Simulator connection.",
            )
        })?;
        // Its Console opens a parameter of Systems Manager.
        let offered = handoff.iter().any(|service| service == "ssm-parameter");
        Ok(Self {
            console: offered.then(|| ConsoleIssuer { api: api.clone() }),
            native_services,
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
