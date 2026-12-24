//! The container a controller-owned loopback transport connects to.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::time::Duration;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use crate::address::Block;
use crate::command::DOCKER_SOCKET;
use crate::guard::{Guard, label, supported_engine, valid_pid};
use crate::plan::{NetworkPlan, lowercase_hex};
use crate::subnets::sort_names;
use crate::system::{Limits, Session, argv};

/// A loopback port that stands for one port of a service on internal-only networks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayBinding {
    pub service: String,
    pub host_port: u16,
    pub port: u16,
    pub networks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRequest {
    pub project: String,
    pub binding: RelayBinding,
    /// Present for guarded runtimes, whose isolation is then verified first.
    pub plan: Option<NetworkPlan>,
}

/// An address and the identity of the daemon, container and networks it was resolved from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayTarget {
    pub host: String,
    pub port: u16,
    pub identity: String,
}

const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(5),
    output: 1024 * 1024,
};

struct Relay<'a> {
    session: &'a Session,
}

/// Resolves a relay request, and fails when the result differs from `expected`. No browser-supplied
/// address, port, container id or network is accepted.
pub(crate) async fn resolve_relay_target(
    session: &Session,
    request: &RelayRequest,
    expected: Option<&RelayTarget>,
) -> Result<RelayTarget> {
    let relay = Relay { session };
    let daemon = relay.daemon().await?;
    if let Some(plan) = &request.plan {
        Guard::new(session).verify_networks(plan).await?;
    }
    let container = relay.container(request).await?;
    let (host, identities) = relay.addresses(request, &container).await?;
    let target = RelayTarget {
        host,
        port: request.binding.port,
        identity: json!([daemon, container["Id"], identities]).to_string(),
    };
    if expected.is_some_and(|expected| *expected != target) {
        fail!("Internal service generation changed.");
    }
    Ok(target)
}

impl Relay<'_> {
    async fn run(&self, program: &str, args: Vec<String>) -> Result<String> {
        let output = self.session.run(program, args, None, LIMITS).await;
        output.map_err(|error| Fault::internal(error.message))
    }
    async fn json(&self, program: &str, args: Vec<String>) -> Result<Value> {
        Ok(serde_json::from_str(&self.run(program, args).await?)?)
    }

    /// The identity of the local daemon process; it changes when Docker restarts.
    async fn daemon(&self) -> Result<String> {
        let host = self.session.host();
        if !host.is_linux() || host.docker_host().is_some_and(|host| host != DOCKER_SOCKET) {
            fail!("Internal transports require a native local Linux Docker Engine.");
        }
        let socket = host.docker_socket()?;
        let pid = host.read("/var/run/docker.pid")?;
        let pid = pid.trim();
        if !socket.trusted
            || !valid_pid(pid)
            || host.read(&format!("/proc/{pid}/comm"))?.trim() != "dockerd"
            || host.read_link(&format!("/proc/{pid}/ns/net"))?
                != host.read_link("/proc/self/ns/net")?
        {
            fail!("Unverified local Docker daemon namespace.");
        }
        let info = self
            .json("docker", argv!["info", "--format", "{{json .}}"])
            .await?;
        if !supported_engine(&info) {
            fail!("Internal transports require native rootful Docker Engine 28.4.x.");
        }
        let stat = host.read(&format!("/proc/{pid}/stat"))?;
        let started = stat
            .split(") ")
            .nth(1)
            .and_then(|fields| fields.split(' ').nth(19))
            .filter(|started| !started.is_empty());
        let id = info["ID"].as_str().filter(|id| !id.is_empty());
        let (Some(started), Some(id)) = (started, id) else {
            fail!("Missing Docker daemon identity.");
        };
        Ok(format!("{pid}:{started}:{}:{id}", socket.inode))
    }

    async fn container(&self, request: &RelayRequest) -> Result<Value> {
        let RelayRequest {
            binding, project, ..
        } = request;
        let word = |text: &str, extra: fn(u8) -> bool| {
            text.bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'_' | b'-') || extra(byte))
        };
        if project.len() < 2
            || project.starts_with(['_', '-'])
            || !word(project, |byte| byte.is_ascii_lowercase())
            || binding.service.is_empty()
            || !word(&binding.service, |byte| byte.is_ascii_alphabetic())
            || binding.port == 0
            || binding.networks.is_empty()
        {
            fail!("Invalid internal transport declaration.");
        }
        let listing = argv![
            "ps",
            "--no-trunc",
            "-q",
            "--filter",
            format!("label=com.docker.compose.project={project}"),
            "--filter",
            format!("label=com.docker.compose.service={}", binding.service),
        ];
        let listing = self.run("docker", listing).await?;
        let ids: Vec<&str> = listing.split_whitespace().collect();
        let [id] = ids.as_slice() else {
            fail!("Internal service instance is not unique.");
        };
        if !full_id(id) {
            fail!("Internal service instance is not unique.");
        }
        let rows = self.json("docker", argv!["inspect", *id]).await?;
        let owned = |container: &Value| {
            let host = &container["HostConfig"];
            container["Id"] == *id
                && container["State"]["Running"] == true
                && label(container, "com.docker.compose.project") == Some(project)
                && label(container, "com.docker.compose.service") == Some(&binding.service)
                && host["Privileged"] == false
                && host["NetworkMode"] != "host"
                && match &host["CapAdd"] {
                    Value::Null => true,
                    Value::Array(added) => added.is_empty(),
                    _ => false,
                }
        };
        match rows.as_array().map(Vec::as_slice) {
            Some([container]) if owned(container) => Ok(container.clone()),
            _ => fail!("Internal service ownership changed."),
        }
    }

    async fn addresses(
        &self,
        request: &RelayRequest,
        container: &Value,
    ) -> Result<(String, Vec<String>)> {
        let RelayRequest {
            binding, project, ..
        } = request;
        let attachments = &container["NetworkSettings"]["Networks"];
        let mut attached: Vec<String> = attachments
            .as_object()
            .map_or_else(Vec::new, |networks| networks.keys().cloned().collect());
        let mut names: Vec<String> = binding
            .networks
            .iter()
            .map(|name| format!("{project}_{name}"))
            .collect();
        sort_names(&mut attached);
        sort_names(&mut names);
        if attached != names {
            fail!("Internal service network attachments changed.");
        }
        let mut args = argv!["network", "inspect"];
        args.extend(names.iter().cloned());
        let networks = self.json("docker", args).await?;
        let Some(networks) = networks
            .as_array()
            .filter(|networks| networks.len() == names.len())
        else {
            fail!("Missing internal network.");
        };
        let mut identities = Vec::with_capacity(names.len());
        let mut host = None;
        for name in &names {
            let egress = request.plan.as_ref().is_some_and(|plan| {
                plan.egress_segments.iter().any(|egress| {
                    format!("{project}_{}", egress.segment.name) == *name
                        && egress.service == binding.service
                })
            });
            let endpoint = &attachments[name];
            let network = networks.iter().find(|network| {
                network["Name"] == name.as_str()
                    && network["Internal"] == !egress
                    && network["Driver"] == "bridge"
                    && network["Labels"]["com.docker.compose.project"] == project.as_str()
                    && endpoint["NetworkID"] == network["Id"]
            });
            let network = network.and_then(|network| {
                Some((network, network["Id"].as_str().filter(|id| full_id(id))?))
            });
            let Some((network, id)) = network else {
                fail!("Internal network ownership changed.");
            };
            let address = self
                .address(network, id, endpoint["IPAddress"].as_str())
                .await?;
            identities.push(format!("{name}:{id}:{address}"));
            if !egress && host.is_none() {
                host = Some(address);
            }
        }
        match host {
            Some(host) => Ok((host, identities)),
            None => fail!("Internal service has no address."),
        }
    }

    /// The address must lie in the network's own subnet and be reached over its own bridge.
    async fn address(&self, network: &Value, id: &str, address: Option<&str>) -> Result<String> {
        let text = address.unwrap_or_default();
        let parsed = text.parse::<IpAddr>().ok().filter(IpAddr::is_ipv4);
        let mut inside = false;
        let configs = network["IPAM"]["Config"].as_array();
        for config in configs.into_iter().flatten() {
            let Some(subnet) = config["Subnet"].as_str().filter(|text| !text.contains(':')) else {
                continue;
            };
            let Some(subnet) = Block::parse(subnet).filter(|_| subnet.contains('/')) else {
                fail!("Invalid internal network subnet.");
            };
            if config["Gateway"] == text {
                fail!("Internal service resolved to a gateway.");
            }
            inside = inside || parsed.is_some_and(|address| subnet.contains(address));
        }
        if !inside {
            fail!("Invalid internal service address.");
        }
        let bridge = network["Options"]["com.docker.network.bridge.name"]
            .as_str()
            .filter(|bridge| !bridge.is_empty())
            .map_or_else(|| format!("br-{}", &id[..12]), str::to_owned);
        let routes = self.json("ip", argv!["-j", "route", "get", text]).await?;
        let direct = |route: &Value| {
            route["dev"] == bridge.as_str()
                && (route["gateway"].is_null() || route["gateway"] == "")
        };
        match routes.as_array().map(Vec::as_slice) {
            Some([route]) if direct(route) => Ok(text.to_owned()),
            _ => fail!("Internal service route leaves its owned bridge."),
        }
    }
}

fn full_id(id: &str) -> bool {
    id.len() == 64 && lowercase_hex(id)
}
