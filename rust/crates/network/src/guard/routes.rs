//! Host routes a plan must not collide with, and the routes inside owned workload namespaces.

use std::collections::HashSet;
use std::net::IpAddr;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::inventory::{SERVICE, owned_by, owner, verify_container};
use super::{Guard, container_id, ip_args, label, owned_sandbox};
use crate::address::{Block, Ipv4Range, canonical, ipv4_text};
use crate::plan::{
    NetworkPlan, NetworkSegment, PublicEndpoint, PublicRoute, missing, segment_gateway,
};
use crate::rules::{FAMILIES, lines};
use crate::system::argv;

fn host_prefix(ipv6: bool) -> u8 {
    if ipv6 { 128 } else { 32 }
}

fn planned_subnet(segment: &NetworkSegment, ipv6: bool) -> &str {
    if ipv6 { &segment.ipv6 } else { &segment.ipv4 }
}

/// A route some containers of a plan need for publications.
#[derive(Debug, Clone)]
struct RouteTarget<'p> {
    segment: &'p NetworkSegment,
    ipv6: bool,
    destination: String,
}

/// One exact return route to a VPN peer.
struct ReplyRoute {
    sandbox: String,
    destination: IpAddr,
    gateway: String,
    device: String,
}

/// Consumers route to the published address; the publisher routes replies to the consumer subnet.
fn publication_route<'p>(
    plan: &'p NetworkPlan,
    networks: &Map<String, Value>,
    route: &'p PublicRoute,
) -> Option<RouteTarget<'p>> {
    let consumer = route.from_project == plan.project;
    let segment = if consumer { &route.from } else { &route.to };
    let attached = networks.get(&format!("{}_{}", plan.project, segment.name))?;
    if attached.is_null() {
        return None;
    }
    let ipv6 = route.address.contains(':');
    let destination = if consumer {
        format!("{}/{}", route.address, host_prefix(ipv6))
    } else {
        planned_subnet(&route.from, ipv6).to_owned()
    };
    Some(RouteTarget {
        segment,
        ipv6,
        destination,
    })
}

/// A namespace holds one route per destination, so a container on several owned segments uses the
/// first segment by name. Installation and audits must agree on that choice.
fn route_targets<'p>(
    plan: &'p NetworkPlan,
    networks: &Map<String, Value>,
) -> impl Iterator<Item = RouteTarget<'p>> {
    let mut chosen: IndexMap<String, RouteTarget<'p>> = IndexMap::new();
    for route in &plan.public_routes {
        let Some(target) = publication_route(plan, networks, route) else {
            continue;
        };
        let current = chosen.get(&target.destination);
        if current.is_none_or(|current| target.segment.name < current.segment.name) {
            chosen.insert(target.destination.clone(), target);
        }
    }
    chosen.into_values()
}

/// The kernel prints RFC 5952 text; planned subnets are built from unpadded words and may not be.
fn canonical_address(address: &str) -> String {
    canonical(address).unwrap_or_else(|| address.to_owned())
}
fn canonical_prefix(destination: &str) -> String {
    if destination == "default" {
        return destination.to_owned();
    }
    match destination.split_once('/') {
        Some((address, prefix)) => format!("{}/{prefix}", canonical_address(address)),
        None => format!(
            "{}/{}",
            canonical_address(destination),
            host_prefix(destination.contains(':'))
        ),
    }
}

/// A retained bridge keeps only the routes its own addresses create: the connected route (or
/// Docker's plain on-link route) to the whole subnet, and the kernel's local, broadcast and
/// anycast routes for its gateway and the subnet's edges. Any other route into the subnet, kernel
/// or not, such as a narrower prefix or a foreign address, still counts as an overlap.
fn own_bridge_route(
    route: &Value,
    destination: Block,
    segment: &NetworkSegment,
    ipv6: bool,
) -> Result<bool> {
    if route["dev"] != segment.bridge.as_str() || destination.address.is_ipv6() != ipv6 {
        return Ok(false);
    }
    let Some(subnet) = Block::parse(planned_subnet(segment, ipv6)) else {
        fail!("Invalid protected bridge allocation.");
    };
    if destination == subnet {
        return Ok(route.get("type").is_none() && route.get("gateway").is_none());
    }
    if route["protocol"] != "kernel" || destination.prefix != host_prefix(ipv6) {
        return Ok(false);
    }
    let gateway = canonical_address(&segment_gateway(segment, ipv6)?);
    let network = subnet.address.to_string();
    let expected = if ipv6 {
        vec![("local", gateway), ("anycast", network)]
    } else {
        let range = Ipv4Range::parse(&segment.ipv4)?;
        vec![
            ("local", gateway),
            ("broadcast", ipv4_text(range.end)),
            ("broadcast", network),
        ]
    };
    let destination = destination.address.to_string();
    Ok(expected
        .iter()
        .any(|(kind, address)| route["type"] == *kind && destination == *address))
}

impl Guard<'_> {
    /// Every destination in the host's routing tables, minus the bridge routes that `owned`
    /// itself creates inside its subnets.
    pub async fn occupied_routes(&self, owned: Option<&NetworkPlan>) -> Result<Vec<String>> {
        let segments = owned.map_or(&[][..], |plan| &plan.segments);
        let mut result = Vec::new();
        for ipv6 in FAMILIES {
            for route in self.host_routes(ipv6).await? {
                if !route.is_object() {
                    fail!("Invalid host route.");
                }
                let destination = match route.get("dst") {
                    None => continue,
                    Some(Value::String(destination)) if destination == "default" => continue,
                    Some(Value::String(destination)) => destination,
                    Some(_) => fail!("Invalid routed destination."),
                };
                let cidr = if destination.contains('/') {
                    destination.clone()
                } else {
                    format!("{destination}/{}", host_prefix(ipv6))
                };
                let mut own = false;
                if let Some(destination) = Block::parse(&cidr) {
                    for segment in segments {
                        own = own || own_bridge_route(&route, destination, segment, ipv6)?;
                    }
                }
                if !own {
                    result.push(cidr);
                }
            }
        }
        Ok(result)
    }

    /// Where a declared service listens on its private network; empty while it does not run.
    pub async fn endpoints(
        &self,
        plan: &NetworkPlan,
        service: &str,
        port: u16,
    ) -> Result<Vec<PublicEndpoint>> {
        let networks = plan.services.get(service).filter(|_| port > 0);
        let Some(networks) = networks else {
            fail!("Invalid declared public service.");
        };
        if networks.len() != 1 {
            fail!("A public service must attach to exactly one private network.");
        }
        let project = format!("label=com.docker.compose.project={}", plan.project);
        let filter = format!("label={SERVICE}={service}");
        let listing = self
            .docker(&["ps", "-q", "--filter", &project, "--filter", &filter])
            .await?;
        let id = match lines(&listing).as_slice() {
            [] => return Ok(Vec::new()),
            [id] if container_id(id) => (*id).to_owned(),
            _ => fail!("Invalid public service instance."),
        };
        let container = &self.inspect_containers(&[&id]).await?[0];
        if !owned_by(container, plan) {
            fail!("Public service generation changed.");
        }
        let mut endpoints = Vec::new();
        for segment in plan.internal_segments() {
            let name = format!("{}_{}", plan.project, segment.name);
            let network = &container["NetworkSettings"]["Networks"][&name];
            let addresses: Vec<String> = [&network["IPAddress"], &network["GlobalIPv6Address"]]
                .into_iter()
                .filter_map(Value::as_str)
                .filter(|address| address.parse::<IpAddr>().is_ok())
                .map(str::to_owned)
                .collect();
            if !addresses.is_empty() {
                endpoints.push(PublicEndpoint {
                    service: service.to_owned(),
                    segment: segment.clone(),
                    addresses,
                    port,
                });
            }
        }
        Ok(endpoints)
    }

    /// The host address of an owned bridge, as Docker and the kernel both report it.
    async fn owned_gateway(
        &self,
        plan: &NetworkPlan,
        segment: &NetworkSegment,
        ipv6: bool,
    ) -> Result<String> {
        let name = format!("{}_{}", plan.project, segment.name);
        let rows = self.docker_json(&["network", "inspect", &name]).await?;
        let subnet = planned_subnet(segment, ipv6);
        let args = argv!["-j", "address", "show", "dev", segment.bridge.as_str()];
        let devices: Value = serde_json::from_str(&self.command("ip", args).await?)?;
        let configured = rows[0]["IPAM"]["Config"]
            .as_array()
            .and_then(|configs| configs.iter().find(|config| config["Subnet"] == subnet))
            .and_then(|config| config["Gateway"].as_str());
        let prefix = Block::parse(subnet).map(|subnet| u64::from(subnet.prefix));
        let assigned = || {
            let addresses = devices[0]["addr_info"].as_array()?;
            let mut matching = addresses.iter().filter(|address| {
                address["scope"] == "global"
                    && address["family"] == if ipv6 { "inet6" } else { "inet" }
                    && address["prefixlen"].as_u64() == prefix
            });
            let only = matching.next()?;
            matching
                .next()
                .is_none()
                .then(|| only["local"].as_str())
                .flatten()
        };
        let expected = segment_gateway(segment, ipv6)?;
        if configured.or_else(assigned) != Some(expected.as_str()) {
            fail!("The owned DMZ route gateway is unavailable.");
        }
        Ok(expected)
    }

    async fn in_namespace(&self, sandbox: &str, command: Vec<String>) -> Result<String> {
        let mut args = vec![format!("--net={sandbox}")];
        args.extend(command);
        self.command("nsenter", args).await
    }

    /// Adds the routes that publications need to every running container of the plan.
    pub async fn route_publications(&self, plan: &NetworkPlan) -> Result<()> {
        if plan.public_routes.is_empty() {
            return Ok(());
        }
        let listing = self.project_containers(&plan.project, false).await?;
        let ids = lines(&listing);
        if ids.is_empty() {
            return Ok(());
        }
        let containers = self.inspect_containers(&ids).await?;
        for container in containers.as_array().ok_or_else(missing)? {
            let sandbox = container["NetworkSettings"]["SandboxKey"].as_str();
            let sandbox = sandbox.filter(|sandbox| owned_sandbox(sandbox));
            let networks = container["NetworkSettings"]["Networks"].as_object();
            let (Some(sandbox), Some(networks), true) =
                (sandbox, networks, owner(container) == Some(&plan.owner))
            else {
                fail!("Public route requires the verified owned runtime network namespace.");
            };
            for target in route_targets(plan, networks) {
                let gateway = self
                    .owned_gateway(plan, target.segment, target.ipv6)
                    .await?;
                let route = ["route", "replace", &target.destination, "via", &gateway];
                self.in_namespace(sandbox, ip_args(target.ipv6, &["ip"], &route))
                    .await?;
            }
        }
        Ok(())
    }

    /// Docker drops these routes whenever it recreates a namespace, so every audit reads them.
    pub(super) async fn verify_publication_routes(
        &self,
        plan: &NetworkPlan,
        containers: &[Value],
    ) -> Result<()> {
        for container in containers {
            if container["State"]["Running"] != true {
                continue;
            }
            let networks = container["NetworkSettings"]["Networks"].as_object();
            let mut expected = Vec::new();
            for target in route_targets(plan, networks.ok_or_else(missing)?) {
                let gateway = segment_gateway(target.segment, target.ipv6)?;
                expected.push(format!(
                    "{} via {}",
                    canonical_prefix(&target.destination),
                    canonical_address(&gateway)
                ));
            }
            let egress = plan
                .egress_segments
                .iter()
                .find(|egress| label(container, SERVICE) == Some(&egress.service));
            if let Some(egress) = egress {
                for ipv6 in FAMILIES {
                    let gateway = segment_gateway(&egress.segment, ipv6)?;
                    expected.push(format!("default via {}", canonical_address(&gateway)));
                }
            }
            if expected.is_empty() && plan.egress_segments.is_empty() {
                continue;
            }
            let sandbox = container["NetworkSettings"]["SandboxKey"].as_str();
            let Some(sandbox) = sandbox.filter(|sandbox| owned_sandbox(sandbox)) else {
                fail!("Public route requires the verified owned runtime network namespace.");
            };
            let mut actual = HashSet::new();
            for ipv6 in FAMILIES {
                actual.extend(self.namespace_routes(sandbox, ipv6).await?);
            }
            if !plan.egress_segments.is_empty()
                && actual
                    .iter()
                    .any(|route| route.starts_with("default via ") && !expected.contains(route))
            {
                fail!("Unexpected Internet default gateway in an owned workload namespace.");
            }
            if expected.iter().any(|route| !actual.contains(route)) {
                fail!("Published DMZ route is missing from an owned workload namespace.");
            }
        }
        Ok(())
    }

    async fn namespace_routes(&self, sandbox: &str, ipv6: bool) -> Result<Vec<String>> {
        let command = ip_args(ipv6, &["ip"], &["-j", "route", "show"]);
        let rows = match serde_json::from_str(&self.in_namespace(sandbox, command).await?)? {
            Value::Array(rows) if rows.len() <= 16_384 => rows,
            _ => fail!("Invalid workload route inventory."),
        };
        let route = |row: &Value| {
            let (destination, gateway) = (row["dst"].as_str()?, row["gateway"].as_str()?);
            Some(format!(
                "{} via {}",
                canonical_prefix(destination),
                canonical_address(gateway)
            ))
        };
        Ok(rows.iter().filter_map(route).collect())
    }

    /// Adds exact return routes to VPN peers, only inside verified owned workload namespaces.
    /// Internal-only bridges have no default route. Packet permissions remain in the VPN rules.
    pub async fn route_vpn_replies(&self, plan: &NetworkPlan, addresses: &[String]) -> Result<()> {
        let mut destinations: Vec<IpAddr> = Vec::new();
        for address in addresses {
            match address.parse() {
                Ok(address) if destinations.contains(&address) => {}
                Ok(address) => destinations.push(address),
                Err(_) => fail!("Invalid bounded VPN reply destinations."),
            }
        }
        if destinations.len() > 200 {
            fail!("Invalid bounded VPN reply destinations.");
        }
        if destinations.is_empty() {
            return Ok(());
        }
        self.verify_networks(plan).await?;
        let listing = self.project_containers(&plan.project, false).await?;
        let ids = lines(&listing);
        if ids.is_empty() || !ids.iter().all(|id| container_id(id)) {
            fail!("VPN reply workloads are unavailable.");
        }
        let containers = match self.inspect_containers(&ids).await? {
            Value::Array(containers) if containers.len() == ids.len() => containers,
            _ => fail!("Invalid VPN reply workload inventory."),
        };
        let mut services = HashSet::new();
        let mut routes = Vec::new();
        for container in &containers {
            services.insert(verify_container(plan, container, &services)?);
            routes.extend(self.reply_routes(plan, container, &destinations).await?);
        }
        if services.len() != plan.services.len() {
            fail!("VPN reply service inventory changed.");
        }
        for route in &routes {
            self.install_reply_route(route).await?;
        }
        Ok(())
    }

    async fn reply_routes(
        &self,
        plan: &NetworkPlan,
        container: &Value,
        destinations: &[IpAddr],
    ) -> Result<Vec<ReplyRoute>> {
        let settings = &container["NetworkSettings"];
        let network = |segment: &NetworkSegment| {
            &settings["Networks"][&format!("{}_{}", plan.project, segment.name)]
        };
        // One route per destination, so replies leave through the first owned segment by name, as
        // publication routes do. A peer that targets another attachment gets no reply. The VPN
        // REPLY rules pair each bridge with its own subnet, so the misrouted reply falls to the
        // final DROP.
        let segment = plan
            .internal_segments()
            .filter(|segment| !network(segment).is_null())
            .min_by(|left, right| left.name.cmp(&right.name));
        let sandbox = settings["SandboxKey"].as_str();
        let sandbox = sandbox.filter(|sandbox| owned_sandbox(sandbox));
        let pid = container["State"]["Pid"].as_u64().filter(|pid| *pid > 0);
        let running = container["State"]["Running"] == true;
        let (Some(segment), Some(sandbox), Some(pid), true) = (segment, sandbox, pid, running)
        else {
            fail!("VPN reply namespace ownership changed.");
        };
        let host = self.session.host();
        let actual = self
            .in_namespace(sandbox, argv!["readlink", "/proc/self/ns/net"])
            .await?;
        if actual == host.read_link("/proc/self/ns/net")?
            || actual != host.read_link(&format!("/proc/{pid}/ns/net"))?
        {
            fail!("VPN reply namespace is not the owned workload namespace.");
        }
        let endpoint = network(segment);
        let mut routes = Vec::with_capacity(destinations.len());
        for destination in destinations {
            let ipv6 = destination.is_ipv6();
            let gateway = self.owned_gateway(plan, segment, ipv6).await?;
            let path = self.namespace_route(sandbox, ipv6, &gateway).await?;
            let source = path.get("prefsrc").filter(|source| !source.is_null());
            let address = if ipv6 {
                "GlobalIPv6Address"
            } else {
                "IPAddress"
            };
            let source = source.unwrap_or(&path["src"]).as_str();
            let device = path["dev"].as_str().filter(|device| {
                (1..=15).contains(&device.len())
                    && device
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
            });
            let direct = (path["gateway"].is_null() || path["gateway"] == "")
                && source.is_some()
                && source == endpoint[address].as_str();
            let Some(device) = device.filter(|_| direct) else {
                fail!("VPN reply gateway is not directly attached to the owned endpoint.");
            };
            routes.push(ReplyRoute {
                sandbox: sandbox.to_owned(),
                destination: *destination,
                gateway,
                device: device.to_owned(),
            });
        }
        Ok(routes)
    }

    async fn namespace_route(&self, sandbox: &str, ipv6: bool, address: &str) -> Result<Value> {
        let command = ip_args(ipv6, &["ip"], &["-j", "route", "get", address]);
        let rows: Value = serde_json::from_str(&self.in_namespace(sandbox, command).await?)?;
        match rows.as_array().map(Vec::as_slice) {
            Some([route]) => Ok(route.clone()),
            _ => fail!("VPN reply route is ambiguous."),
        }
    }

    async fn install_reply_route(&self, route: &ReplyRoute) -> Result<()> {
        let ipv6 = route.destination.is_ipv6();
        let destination = route.destination.to_string();
        let host = format!("{destination}/{}", host_prefix(ipv6));
        let replace = [
            "route",
            "replace",
            &host,
            "via",
            &route.gateway,
            "dev",
            &route.device,
        ];
        self.in_namespace(&route.sandbox, ip_args(ipv6, &["ip"], &replace))
            .await?;
        let observed = self
            .namespace_route(&route.sandbox, ipv6, &destination)
            .await?;
        if observed["gateway"] != route.gateway.as_str() || observed["dev"] != route.device.as_str()
        {
            fail!("VPN reply route readback did not match its owned gateway.");
        }
        Ok(())
    }
}
