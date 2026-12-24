//! Compact Docker subnets: chosen once per environment, then retained with it.

use std::time::Duration;

use indexmap::IndexMap;
use serde_json::Value;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::locale_compare;

use crate::address::{Ipv4Range, ipv4_text};
use crate::command::{Command, CommandFailure, CommandRunner};
use crate::host::InterfaceAddress;
use tenkacloud_yaml::{Map, Yaml, parse, stringify};

/// Compose network name to its allocated IPv4 `/28`.
pub type NetworkSubnets = IndexMap<String, String>;

/// Validates `--docker-network-pool`: an aligned private `/16` through `/24`. An explicit
/// organizer choice, never a guessed LAN/VPN range or daemon-wide change.
pub fn parse_docker_network_pool(cidr: &str) -> Result<String> {
    let range = Ipv4Range::parse(cidr)?;
    if !range.is_private()
        || !(16..=24).contains(&range.prefix)
        || cidr != format!("{}/{}", ipv4_text(range.start), range.prefix)
    {
        fail!(
            "--docker-network-pool must be an aligned private IPv4 /16 through /24 network, separate from LAN/VPN routes."
        );
    }
    Ok(cidr.to_owned())
}

/// The names a Compose service attaches to, before any validation.
pub(crate) fn attached_networks(service: &Yaml) -> Vec<Yaml> {
    let networks = service.as_map().and_then(|service| service.get("networks"));
    match networks {
        None => vec![Yaml::from("default")],
        Some(Yaml::Seq(names)) => names.items().clone(),
        Some(networks) => {
            let names = networks.as_map().map(Map::keys).unwrap_or_default();
            names.into_iter().map(Yaml::from).collect()
        }
    }
}

pub(crate) fn sort_names(names: &mut [String]) {
    names.sort_by(|left, right| locale_compare(left, right));
}

fn network_document(text: &str) -> Result<(Map, Vec<String>)> {
    let document = parse(text)?.value()?;
    let services = document
        .as_map()
        .and_then(|document| document.get("services"));
    let (Some(document), Some(Yaml::Map(services))) = (document.as_map(), services) else {
        fail!("Compose services are required for network accounting.");
    };
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    for (_, service) in services.entries() {
        if service.is_null() {
            fail!("Compose services are required for network accounting.");
        }
        for name in attached_networks(&service) {
            let name = tenkacloud_core::js::to_text(&name.to_json());
            *counts.entry(name).or_default() += 1;
        }
    }
    if counts.values().any(|count| *count > 13) {
        fail!(
            "A compact Docker network supports at most 13 services; this problem needs a reviewed larger allocation."
        );
    }
    let mut names: Vec<String> = counts.into_keys().collect();
    sort_names(&mut names);
    Ok((document.clone(), names))
}

/// Allocates an independent `/28` for each network the services use, skipping `occupied` ranges.
/// Retained and stopped projects keep their addresses, so the caller passes those as occupied.
pub fn allocate_network_subnets(
    text: &str,
    pool: &str,
    occupied: &[String],
) -> Result<NetworkSubnets> {
    let source = Ipv4Range::parse(&parse_docker_network_pool(pool)?)?;
    let occupied = occupied.iter().map(|cidr| Ipv4Range::parse(cidr));
    let blocked = occupied.collect::<Result<Vec<_>>>()?;
    let candidate = |start| Ipv4Range {
        start,
        end: start + 15,
        prefix: 28,
    };
    let mut result = NetworkSubnets::new();
    let mut cursor = source.start;
    for name in network_document(text)?.1 {
        while cursor + 15 <= source.end
            && blocked
                .iter()
                .any(|range| range.overlaps(candidate(cursor)))
        {
            cursor += 16;
        }
        if cursor + 15 > source.end {
            fail!(
                "The configured Docker network pool has no free compact subnets. Retained work was not removed; use a non-overlapping larger pool for new environments or explicitly retire completed ones."
            );
        }
        result.insert(name, format!("{}/28", ipv4_text(cursor)));
        cursor += 16;
    }
    Ok(result)
}

pub(crate) fn valid_subnets<'a>(subnets: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut ranges: Vec<Ipv4Range> = Vec::new();
    for cidr in subnets {
        let range = Ipv4Range::parse(cidr)?;
        if !range.is_private()
            || range.prefix != 28
            || cidr != format!("{}/28", ipv4_text(range.start))
            || ranges.iter().any(|other| other.overlaps(range))
        {
            fail!("Invalid or overlapping retained Docker subnets.");
        }
        ranges.push(range);
    }
    Ok(())
}

/// Writes the retained allocation into a Compose file whose policy was already validated;
/// authors cannot select host networks.
pub fn apply_network_subnets(text: &str, subnets: &NetworkSubnets) -> Result<String> {
    let (document, names) = network_document(text)?;
    let mut allocated: Vec<String> = subnets.keys().cloned().collect();
    sort_names(&mut allocated);
    if allocated != names {
        fail!("Retained Docker network allocation does not match the pinned problem.");
    }
    valid_subnets(
        names
            .iter()
            .filter_map(|name| subnets.get(name))
            .map(String::as_str),
    )?;
    for name in &names {
        let networks = match document.get("networks") {
            Some(Yaml::Map(networks)) => networks,
            None | Some(Yaml::Null) => {
                let networks = Map::default();
                document.set("networks", Yaml::Map(networks.clone()));
                networks
            }
            Some(_) => fail!("Compact networks must remain project-owned and host-allocated."),
        };
        let network = match networks.get(name) {
            Some(Yaml::Map(authored)) => {
                if ["name", "external", "ipam"]
                    .iter()
                    .any(|key| authored.has(key))
                {
                    fail!("Compact networks must remain project-owned and host-allocated.");
                }
                authored.shallow_copy()
            }
            None | Some(Yaml::Null) => Map::default(),
            Some(_) => fail!("Compact networks must remain project-owned and host-allocated."),
        };
        let subnet = Yaml::from(subnets[name].as_str());
        let config = Yaml::Map([("subnet", subnet)].into_iter().collect());
        let config = Yaml::Seq([config].into_iter().collect());
        network.set(
            "ipam",
            Yaml::Map([("config", config)].into_iter().collect()),
        );
        networks.set(name.as_str(), Yaml::Map(network));
    }
    Ok(stringify(&Yaml::Map(document)))
}

/// Why the occupied ranges are unknown. `daemon_unavailable` separates a stopped Docker daemon,
/// which callers may report as such, from every other failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryError {
    Docker { daemon_unavailable: bool },
    Invalid(Fault),
}

impl std::fmt::Display for InventoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Docker { .. } => formatter.write_str(
                "Docker network inventory could not be read. Existing networks and team data were not changed.",
            ),
            Self::Invalid(fault) => fault.fmt(formatter),
        }
    }
}

impl std::error::Error for InventoryError {}

impl From<InventoryError> for Fault {
    fn from(error: InventoryError) -> Self {
        Self::internal(error.to_string())
    }
}

impl From<CommandFailure> for InventoryError {
    fn from(failure: CommandFailure) -> Self {
        const UNAVAILABLE: [&str; 5] = [
            "cannot connect to the docker daemon",
            "failed to connect to the docker api",
            "is the docker daemon running",
            "daemon is not running",
            "error during connect",
        ];
        let detail = if failure.stderr.is_empty() {
            failure.message
        } else {
            failure.stderr
        };
        let detail = detail.to_lowercase();
        Self::Docker {
            daemon_unavailable: UNAVAILABLE.iter().any(|text| detail.contains(text)),
        }
    }
}

/// Every IPv4 range Docker networks and host interfaces already use. Read-only: no pruning,
/// network creation or daemon configuration, and the user's own Docker context applies.
pub async fn occupied_docker_subnets(
    commands: &dyn CommandRunner,
    interfaces: &[InterfaceAddress],
) -> Result<Vec<String>, InventoryError> {
    let docker = |args: Vec<String>| Command {
        program: "docker".to_owned(),
        args,
        input: None,
        timeout: Duration::from_secs(10),
        max_output: 8 * 1024 * 1024,
        local_docker: false,
    };
    let listing = ["network", "ls", "--quiet"].map(str::to_owned).to_vec();
    let listing = commands.run(&docker(listing)).await?;
    let ids: Vec<&str> = listing.split_whitespace().collect();
    let identifier = |id: &&str| {
        (12..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if ids.len() > 4096 || !ids.iter().all(identifier) {
        return Err(InventoryError::Invalid(Fault::internal(
            "Docker network inventory is invalid or too large.",
        )));
    }
    let mut occupied = Vec::new();
    if !ids.is_empty() {
        let mut args = ["network", "inspect", "--format", "{{json .IPAM.Config}}"]
            .map(str::to_owned)
            .to_vec();
        args.extend(ids.iter().map(|id| (*id).to_owned()));
        let rows = commands.run(&docker(args)).await?;
        for row in rows.split('\n') {
            occupied.extend(inventory_row(row).map_err(InventoryError::Invalid)?);
        }
    }
    occupied.extend(interfaces.iter().filter_map(|entry| match entry {
        InterfaceAddress {
            address: std::net::IpAddr::V4(address),
            prefix: Some(prefix),
        } => Some(format!("{address}/{prefix}")),
        _ => None,
    }));
    Ok(occupied)
}

fn inventory_row(row: &str) -> Result<Vec<String>> {
    let configs = match serde_json::from_str(row)? {
        Value::Null => return Ok(Vec::new()),
        Value::Array(configs) => configs,
        _ => fail!("Docker network inventory is invalid or too large."),
    };
    let mut subnets = Vec::new();
    for config in configs {
        match config.get("Subnet") {
            None | Some(Value::Null) => {}
            Some(Value::String(subnet)) if subnet.is_empty() || subnet.contains(':') => {}
            Some(Value::String(subnet)) => subnets.push(subnet.clone()),
            Some(_) => fail!("Docker network inventory is invalid or too large."),
        }
    }
    Ok(subnets)
}
