//! Owner-bound Battle capabilities of a Simulator that runs real guests.
//!
//! The Simulator's EC2 host name is a reserved `.simulator.invalid` label, so the host never fetches
//! participant URLs. A registered URL is matched to the deployment's own slot and probed through the
//! Simulator's operator-only endpoints. Deadlines use this machine's wall clock, the clock the
//! Simulator reads for its configured (protocol 1) domain.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tenkacloud_core::cloud::StackUnit;
use tenkacloud_core::engine::{
    AssertCurrent, Probe, ProbeOptions, ProbeResult, TerminalHandlers, TerminalProcess,
};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{hex, insert_some, sha256_hex};
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_core::object;
use tenkacloud_https::message::{Request, within};
use tenkacloud_https::sigv4::Credentials;
use url::Url;

use super::shell::{self, Shell};
use crate::aws::SimulatorApi;
use crate::guests::Machines;

/// A fixed service of `hello-world-battle`, as the Simulator's receipt names it.
#[derive(Debug, PartialEq, Eq)]
struct Slot {
    name: &'static str,
    port: u16,
    path: &'static str,
}

const SLOTS: [Slot; 2] = [
    Slot {
        name: "frontend",
        port: 80,
        path: "/",
    },
    Slot {
        name: "api",
        port: 8080,
        path: "/healthz",
    },
];
const OPERATOR_TIMEOUT_MS: u64 = 10_000;
const PROBE_WINDOW_MS: i64 = 8_000;
const SETTLE_WAIT_MS: i64 = 12_000;
const SETTLE_POLL_MS: u64 = 250;
const PREFIX: &str = "/_simulator/v1/battle-capabilities";

/// The immutable deployment identity the Simulator binds a receipt to on first resolve.
#[derive(Debug, Clone)]
struct Owner {
    event_id: String,
    team_id: String,
    job_id: String,
    unit_hash: String,
    deployed_at: i64,
    stack_id: String,
    instance_id: String,
}

impl Owner {
    fn of(job: &Job) -> Option<Self> {
        let deployed_at = job.deployed_at.filter(|at| *at != 0)?;
        let unit = StackUnit::of(job).ok()?;
        let instance_id = unit.output("InstanceId").filter(|id| !id.is_empty())?;
        Some(Self {
            event_id: job.event_id.clone(),
            team_id: job.team_id.clone(),
            job_id: job.job_id.clone(),
            unit_hash: sha256_hex(job.unit.as_deref()?),
            deployed_at,
            instance_id: instance_id.to_owned(),
            stack_id: unit.stack_id.filter(|id| !id.is_empty())?,
        })
    }

    /// Exactly the Simulator's own key: length-prefixed fields hashed with SHA-256.
    fn key(&self) -> String {
        let mut digest = Sha256::new();
        for value in [
            &self.event_id,
            &self.team_id,
            &self.job_id,
            &self.unit_hash,
            &self.deployed_at.to_string(),
            &self.stack_id,
            &self.instance_id,
        ] {
            digest.update(format!("{}:{value}", value.len()));
        }
        hex(&digest.finalize())
    }

    fn json(&self) -> Value {
        json!({
            "eventId": self.event_id,
            "teamId": self.team_id,
            "jobId": self.job_id,
            "unitHash": self.unit_hash,
            "deployedAt": self.deployed_at,
            "stackId": self.stack_id,
            "instanceId": self.instance_id,
        })
    }
}

/// The slot a registered URL names: only the deployment's own host, port and path.
fn slot_for(url: &str, host_hint: &str) -> Option<&'static Slot> {
    let url = Url::parse(url).ok()?;
    let plain = url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.query().is_none_or(str::is_empty)
        && url.host_str() == Some(host_hint.to_lowercase().as_str());
    let port = url.port_or_known_default()?;
    SLOTS
        .iter()
        .find(|slot| plain && slot.port == port && slot.path == url.path())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Availability {
    configured: bool,
    protocol_version: i64,
    clock_domain: String,
}

#[derive(Deserialize)]
struct Service {
    name: String,
    path: String,
    port: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mapping {
    #[serde(default)]
    wire_binding: Option<Value>,
    service: Service,
}

#[derive(Deserialize)]
struct Binding {
    endpoints: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    version: i64,
    handle: String,
    clock_domain: String,
    binding: Binding,
    slots: HashMap<String, Mapping>,
}

impl Receipt {
    /// The receipt's own slot must be the problem's service, or this is not that guest.
    fn slot(&self, slot: &Slot) -> Result<(&Mapping, &str)> {
        let mapping = self.slots.get(slot.name).filter(|mapping| {
            mapping.service.port == i64::from(slot.port) && mapping.service.path == slot.path
        });
        let base = self.binding.endpoints.get(slot.name);
        match (mapping, base.filter(|base| !base.is_empty())) {
            (Some(mapping), Some(base)) => Ok((mapping, base)),
            _ => fail!("Simulator Battle receipt does not match the problem's slots."),
        }
    }
}

#[derive(Deserialize)]
struct Seen {
    #[serde(default)]
    status: Option<i64>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
struct Outcome {
    #[serde(default)]
    observation: Option<Seen>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    #[serde(default)]
    result_ready: Option<bool>,
    #[serde(default)]
    settled: Option<bool>,
    #[serde(default)]
    result: Option<Outcome>,
}

pub struct SimulatorBattle {
    api: SimulatorApi,
    operator_token: String,
    clock_domain: String,
    receipts: RefCell<HashMap<String, Rc<Receipt>>>,
    /// The terminals that are open, each with its instance.
    shells: RefCell<Vec<(String, Rc<Shell>)>>,
}

impl SimulatorBattle {
    /// `None` when the Simulator has no configured Battle runtime, including builds that predate it:
    /// Battle problems then stay unavailable.
    pub async fn connect(api: &SimulatorApi, operator_token: &str) -> Result<Option<Rc<Self>>> {
        let body = json!({ "version": 1 });
        let path = format!("{PREFIX}/availability");
        let (status, body) = operator(api, operator_token, &path, &body, 4096).await?;
        if status == 404 {
            return Ok(None);
        }
        let Some(body) = body else {
            fail!("Simulator Battle availability check failed (HTTP {status}).")
        };
        let availability: Availability = serde_json::from_slice(&body)?;
        if !(1..=128).contains(&availability.clock_domain.len()) {
            fail!("Simulator Battle availability names no clock domain.");
        }
        // Protocol 2 requires an owned-clock exchange this host does not implement.
        if !availability.configured || availability.protocol_version != 1 {
            return Ok(None);
        }
        Ok(Some(Rc::new(Self {
            api: api.clone(),
            operator_token: operator_token.to_owned(),
            clock_domain: availability.clock_domain,
            receipts: RefCell::default(),
            shells: RefCell::default(),
        })))
    }

    /// Ends the open terminals of `instance`, and waits until nothing of them is left.
    pub async fn end_shells(&self, instance: &str) -> Result<()> {
        let shells = self.shells.take();
        let (ending, others): (Vec<_>, _) = shells.into_iter().partition(|(of, _)| of == instance);
        *self.shells.borrow_mut() = others;
        for (_, shell) in &ending {
            shell.kill();
        }
        for (_, shell) in ending {
            shell.closed().await?;
        }
        Ok(())
    }

    async fn send(&self, path: &str, body: &Value) -> Result<(u16, Option<Vec<u8>>)> {
        operator(&self.api, &self.operator_token, path, body, 64 * 1024).await
    }

    async fn resolve(
        &self,
        owner: &Owner,
        key: &str,
        assert_current: &AssertCurrent,
    ) -> Result<Rc<Receipt>> {
        assert_current()?;
        if let Some(receipt) = self.receipts.borrow().get(key) {
            return Ok(Rc::clone(receipt));
        }
        let body = json!({ "version": 1, "owner": owner.json(), "key": key });
        let (status, body) = self.send(&format!("{PREFIX}/resolve"), &body).await?;
        let Some(body) = body else {
            // An unready or unregistered guest is a Simulator state, not a participant failure.
            fail!("Simulator Battle receipt unavailable (HTTP {status}).")
        };
        let receipt: Receipt = serde_json::from_slice(&body)?;
        assert_current()?;
        if receipt.version != 1 || receipt.handle.is_empty() {
            fail!("Simulator Battle receipt is invalid.");
        }
        if receipt.clock_domain != self.clock_domain {
            fail!("Simulator Battle receipt names another clock domain.");
        }
        let receipt = Rc::new(receipt);
        self.receipts
            .borrow_mut()
            .insert(key.to_owned(), Rc::clone(&receipt));
        Ok(receipt)
    }

    async fn command(
        &self,
        url: &str,
        body: &Value,
        assert_current: &AssertCurrent,
    ) -> Result<Snapshot> {
        let path = self
            .api
            .url("/")?
            .join(url)
            .map_err(|_| Fault::internal("Simulator Battle receipt names an invalid endpoint."))?
            .path()
            .to_owned();
        assert_current()?;
        let (status, body) = self.send(&path, body).await?;
        let Some(body) = body else {
            fail!("Simulator Battle probe command failed (HTTP {status}).")
        };
        let snapshot = serde_json::from_slice(&body)?;
        assert_current()?;
        Ok(snapshot)
    }
}

#[async_trait(?Send)]
impl Machines for SimulatorBattle {
    /// Ends the terminals, then stops new probe admissions. TenkaCloudSimulator reports a session
    /// that loses its machine as a failure when it stops, and then its files stay.
    async fn seal(&self, job: &Job) -> Result<()> {
        let Some(owner) = Owner::of(job) else {
            return Ok(());
        };
        self.end_shells(&owner.instance_id).await?;
        let key = owner.key();
        self.receipts.borrow_mut().remove(&key);
        let body = json!({ "version": 1, "owner": owner.json(), "key": key });
        let (status, _) = self.send(&format!("{PREFIX}/seal"), &body).await?;
        // 409: the guest never became ready or was already released; deletion still proceeds.
        if !(200..300).contains(&status) && status != 409 {
            fail!("Simulator Battle seal failed (HTTP {status}).");
        }
        Ok(())
    }

    /// A probe for this job's two Battle slots, or `None` when the job is not probeable.
    fn probe(self: Rc<Self>, job: &Job, assert_current: AssertCurrent) -> Option<Rc<dyn Probe>> {
        if job.status != JobStatus::Complete {
            return None;
        }
        let owner = Owner::of(job)?;
        let unit = StackUnit::of(job).ok()?;
        let host_hint = unit.output("Ec2HostHint").filter(|hint| !hint.is_empty())?;
        Some(Rc::new(BattleProbe {
            battle: self,
            key: owner.key(),
            owner,
            host_hint: host_hint.to_owned(),
            assert_current,
        }))
    }

    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let shell = shell::open(&self.api, credentials, region, instance, handlers).await?;
        let mut shells = self.shells.borrow_mut();
        shells.retain(|(_, shell)| !shell.is_over());
        shells.push((instance.to_owned(), Rc::clone(&shell)));
        Ok(shell)
    }
}

/// An operator-only request. The body is `None` for every answer other than a 2xx one.
async fn operator(
    api: &SimulatorApi,
    token: &str,
    path: &str,
    body: &Value,
    limit: usize,
) -> Result<(u16, Option<Vec<u8>>)> {
    within(&*api.transport, OPERATOR_TIMEOUT_MS, async {
        let request = Request::post(api.url(path)?, body.to_string())
            .header("x-simulator-token", token)
            .header("content-type", "application/json");
        let response = api.send(request).await?;
        let status = response.status;
        let body = if response.ok() {
            Some(response.read(limit).await?)
        } else {
            None
        };
        Ok((status, body))
    })
    .await
}

struct BattleProbe {
    battle: Rc<SimulatorBattle>,
    owner: Owner,
    key: String,
    host_hint: String,
    assert_current: AssertCurrent,
}

impl BattleProbe {
    async fn run(&self, url: &str, options: &ProbeOptions) -> Result<ProbeResult> {
        (self.assert_current)()?;
        // Any other URL is not this deployment's service: a failed probe, as an unreachable one.
        let Some(slot) = slot_for(url, &self.host_hint) else {
            return Ok(ProbeResult::default());
        };
        let platform = Rc::clone(&self.battle.api.platform);
        let started = platform.now();
        let receipt = self
            .battle
            .resolve(&self.owner, &self.key, &self.assert_current)
            .await?;
        let (mapping, base) = receipt.slot(slot)?;
        let mut key = [0_u8; 16];
        platform.random(&mut key);
        let command = |name: &str| {
            let mut body = object!({ "version": 1 });
            insert_some(&mut body, "binding", mapping.wire_binding.clone());
            body.insert("service".into(), mapping.service.name.clone().into());
            body.insert("key".into(), hex(&key).into());
            body.insert("command".into(), name.into());
            body
        };
        let mut start = command("start");
        start.insert(
            "deadline".into(),
            json!({
                "domain": receipt.clock_domain,
                "epochMs": platform.now() + PROBE_WINDOW_MS,
            }),
        );
        let mut snapshot = self
            .battle
            .command(
                &format!("{base}/start"),
                &Value::Object(start),
                &self.assert_current,
            )
            .await?;
        let read = Value::Object(command("read"));
        let read_url = format!("{base}/read");
        let wait_until = platform.now() + SETTLE_WAIT_MS;
        // An unsettled probe is a Simulator error, not a participant failure.
        while snapshot.result_ready != Some(true) || snapshot.settled != Some(true) {
            if platform.now() >= wait_until {
                fail!("Simulator Battle probe did not settle.");
            }
            platform.sleep(SETTLE_POLL_MS).await;
            snapshot = self
                .battle
                .command(&read_url, &read, &self.assert_current)
                .await?;
        }
        let seen = snapshot.result.and_then(|result| result.observation);
        let status = seen.as_ref().and_then(|seen| seen.status);
        let status = status.and_then(|status| u16::try_from(status).ok());
        let expected = options.expect_status.as_deref().unwrap_or(&[200]);
        let own_path = seen.and_then(|seen| seen.path).as_deref() == Some(slot.path);
        (self.assert_current)()?;
        Ok(ProbeResult {
            ok: own_path && status.is_some_and(|status| expected.contains(&status)),
            status,
            response_time_ms: u64::try_from(platform.now() - started).unwrap_or(0),
            ..Default::default()
        })
    }
}

#[async_trait(?Send)]
impl Probe for BattleProbe {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
        self.run(url, &options)
            .await
            .unwrap_or_else(|fault| ProbeResult {
                fault: Some(fault),
                ..Default::default()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_keys_equal_the_simulator_encoding() {
        let owner = Owner {
            event_id: "event".into(),
            team_id: "チーム".into(),
            job_id: "job".into(),
            unit_hash: "hash".into(),
            deployed_at: 1_790_726_400_000,
            stack_id: "stack".into(),
            instance_id: "i-0123456789abcdef0".into(),
        };
        assert_eq!(
            owner.key(),
            "96d5eb07729e8f189a28f6ccd118047253564b1258096d666d2b839d7ea811e2"
        );
    }

    #[test]
    fn only_the_deployments_own_host_port_and_path_is_a_slot() {
        let hint = "EC2-1.simulator.invalid";
        let name = |url: &str| slot_for(url, hint).map(|slot| slot.name);
        assert_eq!(name("http://ec2-1.simulator.invalid"), Some("frontend"));
        assert_eq!(name("http://ec2-1.simulator.invalid:80/"), Some("frontend"));
        assert_eq!(
            name("http://ec2-1.simulator.invalid:8080/healthz"),
            Some("api")
        );
        for url in [
            "https://ec2-1.simulator.invalid/",
            "http://ec2-2.simulator.invalid/",
            "http://ec2-1.simulator.invalid/healthz",
            "http://ec2-1.simulator.invalid:8080/",
            "http://ec2-1.simulator.invalid:8081/healthz",
            "http://user@ec2-1.simulator.invalid/",
            "http://ec2-1.simulator.invalid/?next=1",
            "not a url",
        ] {
            assert_eq!(name(url), None, "{url}");
        }
    }
}
