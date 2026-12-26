//! What must hold about the host before any rule is trusted.

use std::net::IpAddr;

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::to_text;

use super::{Guard, ip_args};
use crate::address::Block;
use crate::command::DOCKER_SOCKET;
use crate::plan::NetworkPlan;
use crate::rules::FAMILIES;

pub(crate) fn supported_engine(info: &Value) -> bool {
    let version = to_text(&info["ServerVersion"]);
    let patch = version.strip_prefix("28.4.");
    let mentions = |value: &Value, word: &str| to_text(value).to_lowercase().contains(word);
    info["OSType"] == "linux"
        && patch.is_some_and(|patch| {
            !patch.is_empty() && patch.bytes().all(|byte| byte.is_ascii_digit())
        })
        && !mentions(&info["OperatingSystem"], "desktop")
        && info["SecurityOptions"]
            .as_array()
            .is_some_and(|options| !options.iter().any(|option| mentions(option, "rootless")))
}

pub(crate) fn valid_pid(pid: &str) -> bool {
    (1..=10).contains(&pid.len())
        && !pid.starts_with('0')
        && pid.bytes().all(|byte| byte.is_ascii_digit())
}

/// `major.minor.patch` at the start of a version text.
fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).splitn(3, '.');
    let mut number = |last: bool| {
        let part = parts.next()?;
        let end = part
            .bytes()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(part.len());
        (last || end == part.len())
            .then(|| part[..end].parse().ok())
            .flatten()
    };
    Some((number(false)?, number(false)?, number(true)?))
}

impl Guard<'_> {
    async fn assert_daemon(&self) -> Result<()> {
        let host = self.session.host();
        if !host.is_linux() || host.docker_host().is_some_and(|host| host != DOCKER_SOCKET) {
            fail!(
                "Competition networking requires a native local Linux Docker Engine and host firewall privileges."
            );
        }
        let format = "{{.Endpoints.docker.Host}}";
        let endpoint = self
            .docker(&["context", "inspect", "--format", format])
            .await?;
        if endpoint != DOCKER_SOCKET || !host.docker_socket()?.trusted {
            fail!("Remote Docker is not supported for competition networking.");
        }
        let pid = host.read("/var/run/docker.pid")?;
        let pid = pid.trim();
        if !valid_pid(pid)
            || host.read(&format!("/proc/{pid}/comm"))?.trim() != "dockerd"
            || host.read_link(&format!("/proc/{pid}/ns/net"))?
                != host.read_link("/proc/self/ns/net")?
        {
            fail!(
                "The controller and local Docker daemon must share the verified host network namespace."
            );
        }
        if !supported_engine(
            &self
                .docker_json(&["info", "--format", "{{json .}}"])
                .await?,
        ) {
            fail!(
                "Competition networking currently supports native, rootful Linux Docker Engine 28.4.x only."
            );
        }
        Ok(())
    }

    /// Verifies the daemon, the bridge netfilter settings and Docker's own admission hook.
    pub async fn preflight(&self) -> Result<()> {
        self.assert_daemon().await?;
        for path in [
            "/proc/sys/net/bridge/bridge-nf-call-iptables",
            "/proc/sys/net/bridge/bridge-nf-call-ip6tables",
        ] {
            if self.session.host().read(path)?.trim() != "1" {
                fail!(
                    "Both bridge netfilter families must already be enabled; configuration was not changed."
                );
            }
        }
        let forward = self.appended(false, "FORWARD").await?;
        let first = forward.get(self.closed_prefix(false, "FORWARD").await?);
        if first.map(String::as_str) != Some("-A FORWARD -j DOCKER-USER") {
            fail!(
                "Docker's verified DOCKER-USER admission hook must precede all forwarding rules."
            );
        }
        self.list(false, "DOCKER-USER").await?;
        self.list(true, "FORWARD").await?;
        Ok(())
    }

    /// Refuses Internet destinations that are, or could become, reachable over a protected route.
    pub async fn assert_internet_targets(&self, addresses: &[String]) -> Result<()> {
        self.preflight().await?;
        let compose = self.docker(&["compose", "version", "--short"]).await?;
        if version(&compose).is_none_or(|version| version < (2, 33, 1)) {
            fail!(
                "Internet exceptions require Docker Compose 2.33.1 or newer for gateway priority."
            );
        }
        let protected = self.protected_ranges().await?;
        for address in addresses {
            assert_internet_destination(address, &protected)?;
        }
        Ok(())
    }

    pub(super) async fn assert_plan_targets(&self, plan: &NetworkPlan) -> Result<()> {
        if plan.egress_routes.is_empty() {
            return Ok(());
        }
        let addresses: Vec<String> = plan
            .egress_routes
            .iter()
            .map(|route| route.address.clone())
            .collect();
        self.assert_internet_targets(&addresses).await
    }

    async fn protected_ranges(&self) -> Result<Vec<String>> {
        for ipv6 in FAMILIES {
            let routes = self.host_routes(ipv6).await?;
            let elsewhere = |route: &Value| {
                route["dst"] == "default"
                    && !matches!(&route["table"], Value::Null)
                    && route["table"] != "main"
                    && route["table"] != 254
            };
            if routes.iter().any(elsewhere) {
                fail!("Internet access refuses a default route outside the main routing table.");
            }
        }
        let interfaces = self.session.host().interfaces()?;
        let mut ranges = self.occupied_routes(None).await?;
        ranges.extend(interfaces.iter().map(|entry| entry.address.to_string()));
        ranges.extend(self.docker_subnets().await?);
        Ok(ranges)
    }

    pub(super) async fn host_routes(&self, ipv6: bool) -> Result<Vec<Value>> {
        let args = ip_args(ipv6, &["-j"], &["route", "show", "table", "all"]);
        match serde_json::from_str(&self.command("ip", args).await?)? {
            Value::Array(rows) if rows.len() <= 16_384 => Ok(rows),
            _ => fail!("Invalid host route inventory."),
        }
    }

    /// Subnets of every Docker network. A network may disappear between listing and inspection;
    /// only then is the listing read again.
    async fn docker_subnets(&self) -> Result<Vec<String>> {
        let names = self.network_names().await?;
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut expected = names.len();
        let inspected = match self.inspect_networks(&names).await {
            Ok(rows) => rows,
            Err(error) => {
                let remaining = self.network_names().await?;
                if names.iter().all(|name| remaining.contains(name)) {
                    return Err(error);
                }
                if remaining.is_empty() {
                    return Ok(Vec::new());
                }
                expected = remaining.len();
                self.inspect_networks(&remaining).await?
            }
        };
        let Some(rows) = inspected.as_array().filter(|rows| rows.len() == expected) else {
            fail!("Invalid Docker subnet inventory for Internet access.");
        };
        let mut subnets = Vec::new();
        for row in rows {
            let configs = match row["IPAM"].get("Config") {
                Some(Value::Null) => continue,
                Some(Value::Array(configs)) => configs,
                _ => fail!("Invalid Docker subnet inventory for Internet access."),
            };
            for config in configs {
                match config["Subnet"].as_str() {
                    Some(subnet) => subnets.push(subnet.to_owned()),
                    None => fail!("Invalid Docker subnet."),
                }
            }
        }
        Ok(subnets)
    }
    async fn inspect_networks(&self, names: &[String]) -> Result<Value> {
        let mut args = vec!["network", "inspect"];
        args.extend(names.iter().map(String::as_str));
        self.docker_json(&args).await
    }
}

fn assert_internet_destination(address: &str, protected: &[String]) -> Result<()> {
    let Ok(target) = address.parse::<IpAddr>() else {
        fail!("Invalid Internet destination.");
    };
    for range in protected {
        let Some(range) = Block::parse(range) else {
            fail!("Invalid protected route inventory.");
        };
        if range.contains(target) {
            fail!(
                "Internet destination {address} overlaps a protected host, LAN/VPN or Docker address."
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_versions_compare_numerically() {
        assert_eq!(version("v2.33.1"), Some((2, 33, 1)));
        assert_eq!(version("2.100.0-desktop.1"), Some((2, 100, 0)));
        assert_eq!(version("2.33"), None);
        assert_eq!(version("2.x33.1"), None);
        assert!(version("2.33.0") < Some((2, 33, 1)) && version("10.0.0") > Some((2, 33, 1)));
    }
}
