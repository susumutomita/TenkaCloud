//! Pinned CloudFormation problem definitions and stack units, as stored on jobs.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::{Host, Url};

use crate::error::{Fault, Result};
use crate::fail;
use crate::js;
use crate::model::{Job, SimulatorAuthority};
use crate::pinned::Definition;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotDefault {
    pub from: String,
    /// CloudFormation output key.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointSlot {
    pub slot: String,
    pub default: SlotDefault,
    pub overridable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Whether participants reach a page of the stack only through a gateway of the host.
pub fn relays_page(definition: &Definition) -> Result<bool> {
    Ok(definition.member("webOutputKey")?.is_string())
}

/// Recorded before CreateStack, so an interrupted create can still be cleaned up.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackUnit {
    pub kind: String,
    /// Pinned before CreateStack; absent only for legacy single-connection/AWS jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulator_authority: Option<SimulatorAuthority>,
    pub account_id: String,
    pub role_arn: String,
    pub region: String,
    pub stack_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Map<String, Value>>,
}

impl StackUnit {
    pub fn of(job: &Job) -> Result<Self> {
        let Some(unit) = &job.unit else {
            fail!("Job {} owns no stack.", job.job_id)
        };
        Ok(serde_json::from_str(unit)?)
    }
    pub fn output(&self, key: &str) -> Option<&str> {
        self.outputs.as_ref()?.get(key)?.as_str()
    }
    /// The page of AWS that shows everything the stack does, for whoever is signed in to its
    /// account. A stack that was only just asked for has none yet.
    pub fn console(&self) -> Option<String> {
        let (region, id) = (&self.region, self.stack_id.as_ref()?);
        let id = js::encode_uri_component(id);
        Some(format!(
            "https://{region}.console.aws.amazon.com/cloudformation/home?region={region}#/stacks/events?stackId={id}"
        ))
    }
}

/// The refusal for stacks an older revision deployed into a real AWS account.
pub fn retired_aws_runtime() -> Fault {
    crate::error::refuse_as(
        503,
        "This event contains AWS resources from an older hosting revision. They are not operated by local hosting. Keep their state and use the reviewed cloud or legacy cleanup workflow; no AWS resources were changed.",
        "aws_not_configured",
    )
}

fn public_ipv4(address: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(matches!(a, 0 | 10 | 127 | 224..=255)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 0 || b == 168 || (b == 88 && c == 99)))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}

/// A resolved address the public probe may connect to.
pub fn public_address(address: std::net::IpAddr) -> bool {
    matches!(address, std::net::IpAddr::V4(address) if public_ipv4(address))
}

/// The canonical origin of a Simulator on this machine; a name could resolve elsewhere.
pub fn normalize_simulator_endpoint(value: &str) -> Result<String> {
    let address = value.strip_prefix("http://").unwrap_or_default();
    let address = address.strip_suffix('/').unwrap_or(address);
    let port = |port: &str| {
        let decimal = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
        port.parse::<u16>().ok().filter(|port| decimal && *port > 0)
    };
    let hosts = ["127.0.0.1", "[::1]"].into_iter();
    let mut parsed = hosts.filter_map(|host| {
        let rest = address.strip_prefix(host)?.strip_prefix(':')?;
        Some(format!("http://{host}:{}", port(rest)?))
    });
    match parsed.next() {
        Some(endpoint) => Ok(endpoint),
        None => {
            fail!(
                "Simulator endpoint must be a numeric loopback HTTP address with an explicit port."
            )
        }
    }
}

/// A participant-registered URL the host may probe: public HTTP(S), IPv4 or DNS, no userinfo.
pub fn public_endpoint_url(value: &str) -> Option<Url> {
    if value.is_empty() || js::length(value) > 2048 {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some_and(|password| !password.is_empty())
    {
        return None;
    }
    let public = match url.host()? {
        Host::Ipv4(address) => public_ipv4(address),
        Host::Ipv6(_) => false,
        Host::Domain(name) => {
            name != "localhost"
                && ![".localhost", ".local", ".internal"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
        }
    };
    public.then_some(url)
}

/// Whether an output may only ever be read by server-side coordination.
pub fn private_output_key(key: &str) -> bool {
    key.split('.')
        .any(|part| part.starts_with("CoordinationPrivate"))
}

/// The default URL of a slot from its stack output and appended path.
pub fn resolve_default_url(base: &str, append: Option<&str>) -> Option<String> {
    let Some(append) = append.filter(|path| !path.is_empty()) else {
        return Some(base.to_owned());
    };
    if let Ok(url) = Url::parse(append) {
        return Some(url.into());
    }
    let base = if base.ends_with('/') {
        base.to_owned()
    } else {
        format!("{base}/")
    };
    Url::parse(&base).ok()?.join(append).ok().map(Into::into)
}

pub fn join_url(base: &str, relative: &str) -> String {
    if relative.is_empty() {
        return base.to_owned();
    }
    if let Ok(url) = Url::parse(relative) {
        return url.into();
    }
    format!(
        "{}/{}",
        base.strip_suffix('/').unwrap_or(base),
        relative.strip_prefix('/').unwrap_or(relative)
    )
}
/// Whether an address is a page of the AWS Console, so that a sign-in may lead there.
pub fn is_console_page(address: &str) -> bool {
    let is_console =
        |host: &str| host == "console.aws.amazon.com" || host.ends_with(".console.aws.amazon.com");
    Url::parse(address).is_ok_and(|address| {
        address.scheme() == "https"
            && address.host_str().is_some_and(is_console)
            && address.port().is_none()
            && address.username().is_empty()
            && address.password().is_none()
    })
}
