//! What a pinned composition gains when it runs on isolated networks.

use indexmap::IndexMap;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::internet_access::normalize_internet_access;

use crate::plan::{NetworkPlan, egress_network_name, segment_gateway, valid_name};
use crate::subnets::{apply_network_subnets, attached_networks, sort_names};
use tenkacloud_yaml::{
    Document, Map, NodeId, NodeKind, Seq, Yaml, parse, stringify_without_aliases,
};

const RESERVED_PREFIX: &str = "egress-";

/// For hosts without the isolated networks: refuses a problem that requests Internet access.
pub fn assert_internet_access_unavailable(value: Option<&serde_json::Value>) -> Result<()> {
    if normalize_internet_access(value)?.is_some() {
        fail!(
            "Catalog Internet access is a request, not approval. Internet exceptions need the isolated native network adapter; refusing to start or adopt the environment."
        );
    }
    Ok(())
}

fn section(document: &Yaml, name: &str) -> Option<Map> {
    let section = document.as_map().and_then(|document| document.get(name));
    section.and_then(|section| section.as_map().cloned())
}

fn required_section(document: &Yaml, name: &str) -> Result<Map> {
    match section(document, name) {
        Some(section) => Ok(section),
        None => fail!("Compose {name} are required for network isolation."),
    }
}

/// Each service with its networks, all of which must be planned segments.
pub(crate) fn owned_services(
    text: &str,
    names: &[String],
) -> Result<IndexMap<String, Vec<String>>> {
    let document = parse(text)?.value()?;
    let mut services = IndexMap::new();
    for (name, service) in required_section(&document, "services")?.entries() {
        if service.as_map().is_none() {
            fail!("Invalid owned service network declaration.");
        }
        let networks: Option<Vec<String>> = attached_networks(&service)
            .iter()
            .map(|network| network.as_str().map(str::to_owned))
            .collect();
        let owned = networks.filter(|networks| {
            valid_name(&name)
                && !networks.is_empty()
                && networks.iter().all(|network| names.contains(network))
        });
        let Some(mut networks) = owned else {
            fail!("Invalid owned service network declaration.");
        };
        sort_names(&mut networks);
        services.insert(name, networks);
    }
    Ok(services)
}

/// The composition a guarded runtime starts from: the plan's bridges, addresses and owner labels,
/// no restart policy, and DNS only through the segment gateway for services with Internet access.
/// Only a host-generated, pinned composition may be passed in.
pub fn isolated_compose(text: &str, plan: &NetworkPlan) -> Result<String> {
    let egress: Vec<String> = plan
        .egress_segments
        .iter()
        .map(|segment| segment.service.clone())
        .collect();
    let subnets = plan.segments.iter();
    let subnets = subnets.map(|segment| (segment.name.clone(), segment.ipv4.clone()));
    let text = apply_network_subnets(&egress_compose_source(text, &egress)?, &subnets.collect())?;
    let document = parse(&text)?.value()?;
    let networks = required_section(&document, "networks")?;
    let services = required_section(&document, "services")?;
    let map = |entries: Vec<(&str, Yaml)>| Yaml::Map(entries.into_iter().collect());
    for segment in &plan.segments {
        let address = |subnet: &str, ipv6| -> Result<Yaml> {
            Ok(map(vec![
                ("subnet", subnet.into()),
                ("gateway", segment_gateway(segment, ipv6)?.into()),
            ]))
        };
        let config = [
            address(&segment.ipv4, false)?,
            address(&segment.ipv6, true)?,
        ];
        let bridge = Yaml::from(segment.bridge.as_str());
        let network = map(vec![
            ("driver", "bridge".into()),
            ("internal", (!plan.is_egress(segment)).into()),
            ("enable_ipv6", true.into()),
            (
                "driver_opts",
                map(vec![("com.docker.network.bridge.name", bridge)]),
            ),
            (
                "labels",
                map(vec![(
                    "tenkacloud.isolation.owner",
                    plan.owner.as_str().into(),
                )]),
            ),
            (
                "ipam",
                map(vec![("config", Yaml::Seq(config.into_iter().collect()))]),
            ),
        ]);
        networks.set(segment.name.as_str(), network);
    }
    for egress in &plan.egress_segments {
        let name = &egress.service;
        let Some(Yaml::Map(service)) = services.get(name) else {
            fail!("Internet request names an undeclared service.");
        };
        if service.has("dns") {
            fail!("services.{name}.dns is not in the reviewed allowlist");
        }
        // Explicit DNS prevents Docker forwarding loopback-resolver queries from the host namespace.
        let gateway = Yaml::from(segment_gateway(&egress.segment, false)?);
        service.set("dns", Yaml::Seq([gateway].into_iter().collect()));
    }
    for (_, service) in services.entries() {
        let Some(service) = service.as_map() else {
            fail!("Invalid owned service network declaration.");
        };
        service.set("restart", "no".into());
        service.set(
            "labels",
            map(vec![
                ("tenkacloud.isolation.owner", plan.owner.as_str().into()),
                (
                    "tenkacloud.isolation.generation",
                    plan.generation.as_str().into(),
                ),
            ]),
        );
    }
    Ok(stringify_without_aliases(&document))
}

fn has_alias(document: &Document, id: NodeId) -> bool {
    match &document.node(id).kind {
        NodeKind::Alias(_) => true,
        NodeKind::Scalar { .. } => false,
        NodeKind::Seq(items) => items.iter().any(|item| has_alias(document, *item)),
        NodeKind::Map(entries) => entries
            .iter()
            .any(|(key, value)| has_alias(document, *key) || has_alias(document, *value)),
    }
}

/// Adds one dedicated network per service with Internet requests, and refuses compositions that
/// try to name or prioritize such a network themselves. Without `services` the text is unchanged.
pub fn egress_compose_source(text: &str, services: &[String]) -> Result<String> {
    let parsed = parse(text)?;
    if !services.is_empty() && parsed.root().is_some_and(|root| has_alias(&parsed, root)) {
        fail!("YAML aliases cannot be used with Internet attachments.");
    }
    let document = parsed.value()?;
    let mut authored = section(&document, "networks").map_or_else(Vec::new, |map| map.keys());
    let declared = section(&document, "services").unwrap_or_default();
    for (_, service) in declared.entries() {
        let names = attached_networks(&service);
        authored.extend(names.iter().filter_map(Yaml::as_str).map(str::to_owned));
    }
    if authored
        .iter()
        .any(|name| name.starts_with(RESERVED_PREFIX))
    {
        fail!("Authored networks cannot use the reserved egress- prefix.");
    }
    if services.is_empty() {
        return Ok(text.to_owned());
    }
    let Some(root) = document.as_map() else {
        fail!("Internet request names an undeclared service.");
    };
    let networks = match root.get("networks") {
        None | Some(Yaml::Null) => Map::default(),
        Some(Yaml::Map(networks)) => networks,
        Some(_) => fail!("Compose networks must be a mapping."),
    };
    root.set("networks", Yaml::Map(networks.clone()));
    for (index, name) in services.iter().enumerate() {
        if services[..index].contains(name) {
            continue;
        }
        let Some(Yaml::Map(service)) = declared.get(name) else {
            fail!("Internet request names an undeclared service.");
        };
        let network = egress_network_name(name);
        if networks.has(&network) {
            fail!("Internet network name collision.");
        }
        networks.set(network.as_str(), Yaml::Map(Map::default()));
        let attached = match service.get("networks") {
            None | Some(Yaml::Null) => attachments(&Seq::from_iter([Yaml::from("default")]))?,
            Some(Yaml::Seq(names)) => attachments(&names)?,
            Some(Yaml::Map(attached)) => attached.shallow_copy(),
            Some(_) => fail!("Invalid owned service network declaration."),
        };
        let prioritized = |(_, attachment): &(String, Yaml)| {
            attachment
                .as_map()
                .is_some_and(|attachment| attachment.has("gw_priority"))
        };
        if attached.entries().iter().any(prioritized) {
            fail!("Authored gateway priorities cannot override Internet isolation.");
        }
        let priority = [("gw_priority", Yaml::Number(1.0))].into_iter().collect();
        attached.set(network, Yaml::Map(priority));
        service.set("networks", Yaml::Map(attached));
    }
    Ok(stringify_without_aliases(&document))
}

fn attachments(names: &Seq) -> Result<Map> {
    let attachments = Map::default();
    for name in names.items().iter() {
        let Some(name) = name.as_str() else {
            fail!("Invalid owned service network declaration.");
        };
        attachments.set(name, Yaml::Map(Map::default()));
    }
    Ok(attachments)
}

/// Checks the final transport output independently of how the attachments were constructed.
pub fn assert_egress_compose(text: &str, plan: &NetworkPlan) -> Result<()> {
    let names: Vec<String> = plan
        .segments
        .iter()
        .map(|segment| segment.name.clone())
        .collect();
    let services = owned_services(text, &names)?;
    if services != plan.services {
        fail!("Final Compose service attachments differ from the guard plan.");
    }
    let declared = required_section(&parse(text)?.value()?, "services")?;
    for (name, networks) in &services {
        let egress = plan
            .egress_segments
            .iter()
            .filter(|egress| egress.service == *name);
        let mut expected = Vec::new();
        let mut gateways = Vec::new();
        for egress in egress {
            expected.push(egress.segment.name.clone());
            gateways.push(serde_json::Value::from(segment_gateway(
                &egress.segment,
                false,
            )?));
        }
        sort_names(&mut expected);
        let attached = networks
            .iter()
            .filter(|network| network.starts_with(RESERVED_PREFIX));
        if !attached.eq(expected.iter())
            || expected
                .iter()
                .any(|network| *network != egress_network_name(name))
        {
            fail!("Final Compose has an unauthorized Internet attachment.");
        }
        let dns = declared
            .get(name)
            .and_then(|service| service.as_map().and_then(|service| service.get("dns")));
        if !gateways.is_empty()
            && dns.map(|dns| dns.to_json()) != Some(serde_json::Value::Array(gateways))
        {
            fail!("Final Compose Internet DNS must be exactly its segment gateway.");
        }
    }
    if plan
        .egress_segments
        .iter()
        .any(|egress| !services.contains_key(&egress.service))
    {
        fail!("Final Compose is missing an Internet service.");
    }
    Ok(())
}
