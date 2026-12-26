//! The controller's own record of who owns which bridge. Neither packet source addresses nor
//! browser selectors ever own a segment.

use std::net::IpAddr;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::internet_access::InternetRequest;
use tenkacloud_core::js::sha256_hex;

use crate::address::{Block, Ipv4Range, ipv4_text};
use crate::compose::owned_services;
use crate::subnets::{NetworkSubnets, sort_names, valid_subnets};

pub(crate) const MAX_PUBLIC_ROUTES: usize = 256;

/// One Compose network of an environment and the host bridge it owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSegment {
    pub name: String,
    pub bridge: String,
    pub ipv4: String,
    pub ipv6: String,
}

/// A segment that exists only for one service's approved Internet exceptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressSegment {
    pub segment: NetworkSegment,
    pub service: String,
}

/// One approved destination of a service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressRoute {
    pub request_id: String,
    pub service: String,
    pub segment: NetworkSegment,
    pub address: String,
    pub port: u16,
}

/// Where a published service actually listens, as resolved from its owned containers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicEndpoint {
    pub service: String,
    pub segment: NetworkSegment,
    pub addresses: Vec<String>,
    pub port: u16,
}

/// Permission for one segment to open connections to one published address and port.
/// Serializes as the `publicNetworkRoutes` entry of a retained runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicRoute {
    pub from: NetworkSegment,
    pub to: NetworkSegment,
    pub address: String,
    pub port: u16,
    pub service: String,
    pub publisher_project: String,
    pub publisher_owner: String,
    pub from_project: String,
    pub from_owner: String,
}

/// Everything the guard may create, verify or remove for one environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkPlan {
    pub project: String,
    pub owner: String,
    pub generation: String,
    pub input_chain: String,
    pub forward_chain: String,
    pub segments: Vec<NetworkSegment>,
    pub services: IndexMap<String, Vec<String>>,
    pub event_id: String,
    pub public_routes: Vec<PublicRoute>,
    pub egress_segments: Vec<EgressSegment>,
    pub egress_routes: Vec<EgressRoute>,
}

impl NetworkPlan {
    pub(crate) fn is_egress(&self, segment: &NetworkSegment) -> bool {
        self.egress_segments
            .iter()
            .any(|egress| egress.segment.bridge == segment.bridge)
    }
    pub(crate) fn internal_segments(&self) -> impl Iterator<Item = &NetworkSegment> {
        self.segments
            .iter()
            .filter(|segment| !self.is_egress(segment))
    }
}

/// What a plan is derived from besides its project and subnets.
#[derive(Debug, Clone, Copy)]
pub struct PlanSource<'a> {
    /// The composition after [`crate::egress_compose_source`].
    pub compose_text: &'a str,
    /// The pinned problem definition; its hash is the plan's generation.
    pub definition: &'a str,
    pub event_id: Option<&'a str>,
    pub egress: &'a [InternetRequest],
}

/// The identifiers Compose networks and services may use here.
pub(crate) fn valid_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

pub(crate) fn valid_project(project: &str) -> bool {
    project.strip_prefix("tch-").is_some_and(|name| {
        (1..=128).contains(&name.len())
            && name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte)
            })
    })
}

pub(crate) fn lowercase_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn valid_owner(owner: &str) -> bool {
    owner
        .strip_prefix("tc-isolation-v1:")
        .is_some_and(|digest| digest.len() == 64 && lowercase_hex(digest))
}

pub(crate) fn missing() -> Fault {
    Fault::internal("Required competition runtime state is missing.")
}

/// Derives the plan of one environment. The same inputs always give the same bridges, chains and
/// owner label, so a restarted host recognizes what it created before.
pub fn network_plan(
    project: &str,
    subnets: &NetworkSubnets,
    source: Option<PlanSource<'_>>,
) -> Result<NetworkPlan> {
    if !valid_project(project) {
        fail!("Invalid local network owner.");
    }
    let mut names: Vec<String> = subnets.keys().cloned().collect();
    sort_names(&mut names);
    if names.is_empty() || names.len() > 32 {
        fail!("Invalid local network segment count.");
    }
    valid_subnets(names.iter().map(|name| subnets[name].as_str()))?;
    let generation = sha256_hex(source.map_or(project, |source| source.definition));
    let identity = sha256_hex(format!("{project}/{generation}"));
    let egress = source.map_or(&[][..], |source| source.egress);
    let requested = |name: &str| {
        let mut requests = egress.iter();
        requests.find(|request| egress_network_name(&request.service) == name)
    };
    let mut segments = Vec::with_capacity(names.len());
    for name in &names {
        if !valid_name(name) {
            fail!("Invalid local segment name.");
        }
        let digest = sha256_hex(format!("{project}/{name}"));
        let word = |offset: usize| {
            let word = digest[offset..offset + 4].trim_start_matches('0');
            if word.is_empty() { "0" } else { word }
        };
        let kind = if requested(name).is_some() {
            "tce"
        } else {
            "tci"
        };
        segments.push(NetworkSegment {
            bridge: format!("{kind}{}", &digest[..12]),
            ipv4: subnets[name].clone(),
            ipv6: format!("fd33:{}:{}:{}::/64", word(0), word(4), word(8)),
            name: name.clone(),
        });
    }
    let services = match source {
        Some(source) => owned_services(source.compose_text, &names)?,
        None => IndexMap::new(),
    };
    let egress_segments: Vec<EgressSegment> = segments
        .iter()
        .filter_map(|segment| {
            requested(&segment.name).map(|request| EgressSegment {
                segment: segment.clone(),
                service: request.service.clone(),
            })
        })
        .collect();
    let egress_routes = egress.iter().map(|request| {
        let owner = egress_segments
            .iter()
            .find(|segment| segment.service == request.service);
        Ok(EgressRoute {
            request_id: request.id.clone(),
            service: request.service.clone(),
            segment: owner.ok_or_else(missing)?.segment.clone(),
            address: request.destination.clone(),
            port: request.port,
        })
    });
    let egress_routes = egress_routes.collect::<Result<_>>()?;
    Ok(NetworkPlan {
        project: project.to_owned(),
        owner: format!("tc-isolation-v1:{identity}"),
        generation,
        input_chain: format!("TCI_{}_I", &identity[..16]),
        forward_chain: format!("TCI_{}_F", &identity[..16]),
        segments,
        services,
        event_id: source
            .and_then(|source| source.event_id)
            .unwrap_or(project)
            .to_owned(),
        public_routes: Vec::new(),
        egress_segments,
        egress_routes,
    })
}

/// One environment that publishes services, with the endpoints the controller resolved for it.
#[derive(Debug, Clone)]
pub struct Publisher<'a> {
    pub plan: &'a NetworkPlan,
    pub endpoints: Vec<PublicEndpoint>,
}

/// `plan` with the publication routes it takes part in, as source or as publisher. Only endpoints
/// of another owned runtime in the same event are eligible.
pub fn shared_network_plan(
    plan: &NetworkPlan,
    publishers: &[Publisher<'_>],
    participants: &[&NetworkPlan],
) -> Result<NetworkPlan> {
    let mut public_routes = Vec::new();
    for publisher in publishers {
        if publisher.plan.event_id != plan.event_id {
            continue;
        }
        for endpoint in &publisher.endpoints {
            endpoint_routes(
                plan,
                publisher.plan,
                endpoint,
                participants,
                &mut public_routes,
            )?;
        }
    }
    if public_routes.len() > MAX_PUBLIC_ROUTES {
        fail!("DMZ publication rule budget exceeded.");
    }
    Ok(NetworkPlan {
        public_routes,
        ..plan.clone()
    })
}

fn endpoint_routes(
    plan: &NetworkPlan,
    publisher: &NetworkPlan,
    endpoint: &PublicEndpoint,
    participants: &[&NetworkPlan],
    routes: &mut Vec<PublicRoute>,
) -> Result<()> {
    if !publisher.segments.contains(&endpoint.segment)
        || !valid_name(&endpoint.service)
        || endpoint.port == 0
    {
        fail!("Invalid owned DMZ endpoint.");
    }
    for address in &endpoint.addresses {
        assert_endpoint_address(endpoint, address)?;
        for participant in participants {
            if participant.event_id != plan.event_id
                || participant.project == publisher.project
                || (participant.project != plan.project && publisher.project != plan.project)
            {
                continue;
            }
            routes.extend(participant.internal_segments().map(|from| PublicRoute {
                from: from.clone(),
                to: endpoint.segment.clone(),
                address: address.clone(),
                port: endpoint.port,
                service: endpoint.service.clone(),
                publisher_project: publisher.project.clone(),
                publisher_owner: publisher.owner.clone(),
                from_project: participant.project.clone(),
                from_owner: participant.owner.clone(),
            }));
        }
    }
    Ok(())
}

fn assert_endpoint_address(endpoint: &PublicEndpoint, address: &str) -> Result<()> {
    let Ok(address) = address.parse::<IpAddr>() else {
        fail!("Invalid DMZ address family.");
    };
    let subnet = match address {
        IpAddr::V4(_) => &endpoint.segment.ipv4,
        IpAddr::V6(_) => &endpoint.segment.ipv6,
    };
    if !Block::parse(subnet).is_some_and(|subnet| subnet.contains(address)) {
        fail!("DMZ address does not belong to its publisher's owned segment.");
    }
    Ok(())
}

/// `plan` with the routes a runtime retained. Durable rows are private controller output, but
/// each is derived again from its projects before any tool runs with it.
pub fn retained_public_plan(plan: &NetworkPlan, value: Option<&Value>) -> Result<NetworkPlan> {
    let Some(value) = value else {
        return Ok(plan.clone());
    };
    let Some(rows) = value
        .as_array()
        .filter(|rows| rows.len() <= MAX_PUBLIC_ROUTES)
    else {
        fail!("Invalid retained DMZ rule budget.");
    };
    let routes = rows.iter().map(|row| retained_route(plan, row));
    Ok(NetworkPlan {
        public_routes: routes.collect::<Result<_>>()?,
        ..plan.clone()
    })
}

fn retained_route(plan: &NetworkPlan, row: &Value) -> Result<PublicRoute> {
    let Ok(entry) = PublicRoute::deserialize(row) else {
        fail!("Invalid retained DMZ route.");
    };
    let bridge = entry.to.bridge.strip_prefix("tci");
    if !bridge.is_some_and(|digest| digest.len() == 12 && lowercase_hex(digest))
        || !valid_project(&entry.publisher_project)
        || !valid_project(&entry.from_project)
        || !valid_owner(&entry.publisher_owner)
        || !valid_owner(&entry.from_owner)
    {
        fail!("Retained DMZ owner does not match the private controller plan.");
    }
    let derived = |project: &str, owner: &str, segment: &NetworkSegment, message: &str| {
        let subnets = [(segment.name.clone(), segment.ipv4.clone())];
        let derived = network_plan(project, &subnets.into_iter().collect(), None)?;
        if derived.segments != [segment.clone()] {
            fail!("{message}");
        }
        Ok(NetworkPlan {
            event_id: plan.event_id.clone(),
            owner: owner.to_owned(),
            ..derived
        })
    };
    let peer = derived(
        &entry.publisher_project,
        &entry.publisher_owner,
        &entry.to,
        "Retained DMZ bridge allocation changed.",
    )?;
    let source = derived(
        &entry.from_project,
        &entry.from_owner,
        &entry.from,
        "Retained DMZ source allocation changed.",
    )?;
    let own = |project: &str| project == plan.project;
    if (!own(&entry.from_project) && !own(&entry.publisher_project))
        || (own(&entry.from_project) && entry.from_owner != plan.owner)
        || (own(&entry.publisher_project) && entry.publisher_owner != plan.owner)
    {
        fail!("Retained DMZ permission does not belong to this runtime.");
    }
    let publisher = Publisher {
        endpoints: vec![PublicEndpoint {
            service: entry.service.clone(),
            segment: entry.to.clone(),
            addresses: vec![entry.address.clone()],
            port: entry.port,
        }],
        plan: &peer,
    };
    let checked = shared_network_plan(plan, &[publisher], &[&source])?;
    let route = checked.public_routes.into_iter().next();
    route.ok_or_else(|| Fault::internal("Invalid retained DMZ address."))
}

const OVERLAP: &str = "Competition network overlaps an existing host, LAN/VPN or runtime range.";

/// Only the organizer can clear a colliding host route, so halts report this failure by name.
pub fn is_network_overlap(fault: &Fault) -> bool {
    matches!(fault, Fault::Internal(message) if message == OVERLAP)
}

/// Refuses a plan whose subnets collide with `occupied`, which must include LAN/VPN routes and
/// not just interface addresses.
pub fn assert_no_network_overlap(plan: &NetworkPlan, occupied: &[String]) -> Result<()> {
    let block = |text: &str| {
        let block = Block::parse(text);
        block.ok_or_else(|| Fault::internal("Invalid protected route inventory."))
    };
    let occupied = occupied.iter().map(|text| block(text));
    let occupied = occupied.collect::<Result<Vec<_>>>()?;
    for segment in &plan.segments {
        for subnet in [&segment.ipv4, &segment.ipv6] {
            let subnet = block(subnet)?;
            if occupied.iter().any(|existing| existing.overlaps(subnet)) {
                fail!("{OVERLAP}");
            }
        }
    }
    Ok(())
}

/// The host's own address on a segment, protected even before Docker creates the bridge.
pub fn segment_gateway(segment: &NetworkSegment, ipv6: bool) -> Result<String> {
    if ipv6 {
        return match segment.ipv6.strip_suffix("::/64") {
            Some(prefix) => Ok(format!("{prefix}::1")),
            None => fail!("Invalid protected bridge allocation."),
        };
    }
    let Ok(subnet) = Ipv4Range::parse(&segment.ipv4) else {
        fail!("Invalid protected bridge allocation.");
    };
    Ok(ipv4_text(subnet.start + 1))
}

/// The Compose network that carries only this service's approved Internet traffic.
pub fn egress_network_name(service: &str) -> String {
    format!("egress-{}", &sha256_hex(service)[..12])
}
