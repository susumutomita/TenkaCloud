//! Whether Docker's networks and containers still are the ones a plan owns.

use std::collections::HashSet;

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{Guard, container_id, label};
use crate::plan::{NetworkPlan, NetworkSegment, missing, segment_gateway};
use crate::rules::lines;
use crate::subnets::sort_names;

const OWNER: &str = "tenkacloud.isolation.owner";
const GENERATION: &str = "tenkacloud.isolation.generation";
const PROJECT: &str = "com.docker.compose.project";
pub(super) const SERVICE: &str = "com.docker.compose.service";
const BRIDGE: &str = "com.docker.network.bridge.name";

pub(super) fn owned_by(container: &Value, plan: &NetworkPlan) -> bool {
    label(container, OWNER) == Some(&plan.owner)
        && label(container, GENERATION) == Some(&plan.generation)
}

pub(super) fn owned_by_project(container: &Value, plan: &NetworkPlan) -> bool {
    label(container, PROJECT) == Some(&plan.project) && owned_by(container, plan)
}

pub(super) fn owner(container: &Value) -> Option<&str> {
    label(container, OWNER)
}

/// The one row an inspection of a single object returns.
fn single(rows: &Value) -> Option<&Value> {
    match rows.as_array().map(Vec::as_slice) {
        Some([row]) => Some(row),
        _ => None,
    }
}

fn network_owner(network: &Value) -> Option<&str> {
    network["Labels"][OWNER].as_str()
}
fn network_bridge(network: &Value) -> Option<&str> {
    network["Options"][BRIDGE].as_str()
}
fn endpoint_ids(network: &Value) -> Vec<&str> {
    let containers = network["Containers"].as_object();
    containers.map_or_else(Vec::new, |containers| {
        containers.keys().map(String::as_str).collect()
    })
}

impl Guard<'_> {
    async fn inspect_network(&self, project: &str, segment: &str) -> Result<Value> {
        self.docker_json(&["network", "inspect", &format!("{project}_{segment}")])
            .await
    }
    pub(super) async fn inspect_containers(&self, ids: &[&str]) -> Result<Value> {
        let mut args = vec!["inspect"];
        args.extend(ids);
        self.docker_json(&args).await
    }

    /// Every planned bridge is either absent, or exactly the network this plan would create.
    pub(super) async fn assert_ownership(
        &self,
        plan: &NetworkPlan,
        require_present: bool,
    ) -> Result<()> {
        let names = self.network_names().await?;
        for segment in &plan.segments {
            let name = format!("{}_{}", plan.project, segment.name);
            let present = self.bridge_exists(segment);
            if !names.contains(&name) {
                if require_present || present {
                    fail!("Competition bridge is missing or belongs to another runtime.");
                }
                continue;
            }
            let rows = self.inspect_network(&plan.project, &segment.name).await?;
            assert_network(single(&rows), plan, segment, present)?;
        }
        Ok(())
    }
    pub(super) fn bridge_exists(&self, segment: &NetworkSegment) -> bool {
        let path = format!("/sys/class/net/{}/bridge", segment.bridge);
        self.session.host().exists(&path)
    }

    pub(super) async fn verify_network_inventory(&self, plan: &NetworkPlan) -> Result<()> {
        self.assert_ownership(plan, true).await?;
        let listing = self.project_containers(&plan.project, true).await?;
        let ids = lines(&listing);
        if ids.len() > 256 || !ids.iter().all(|id| container_id(id)) {
            fail!("Invalid competition container inventory.");
        }
        if ids.is_empty() && !plan.services.is_empty() {
            fail!("Competition workloads are missing.");
        }
        let containers = self.verify_containers(plan, &ids).await?;
        let mut attached = HashSet::new();
        for container in &containers {
            attached.insert(container["Id"].as_str().ok_or_else(missing)?);
        }
        for segment in &plan.segments {
            let rows = self.inspect_network(&plan.project, &segment.name).await?;
            let endpoints = endpoint_ids(&rows[0]);
            let egress = plan
                .egress_segments
                .iter()
                .find(|egress| egress.segment.name == segment.name);
            if let Some(egress) = egress {
                let owned = |container: &Value| {
                    container["Id"].as_str() == endpoints.first().copied()
                        && label(container, SERVICE) == Some(&egress.service)
                };
                if endpoints.len() != 1 || !containers.iter().any(owned) {
                    fail!("Internet network must contain exactly its owned service container.");
                }
            }
            if endpoints.iter().any(|id| !attached.contains(id)) {
                fail!("Competition network has an unowned endpoint.");
            }
        }
        self.verify_public_targets(plan).await?;
        self.verify_publication_routes(plan, &containers).await
    }

    async fn verify_containers(&self, plan: &NetworkPlan, ids: &[&str]) -> Result<Vec<Value>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let containers = match self.inspect_containers(ids).await? {
            Value::Array(containers) if containers.len() == ids.len() => containers,
            _ => fail!("Invalid competition workload inspection."),
        };
        let mut services = HashSet::new();
        for container in &containers {
            services.insert(verify_container(plan, container, &services)?);
        }
        if services.len() != plan.services.len() {
            fail!("Declared competition service is missing.");
        }
        Ok(containers)
    }

    /// Each publication still leads to the service, owner and bridge it was granted for.
    async fn verify_public_targets(&self, plan: &NetworkPlan) -> Result<()> {
        for route in &plan.public_routes {
            let rows = self
                .inspect_network(&route.publisher_project, &route.to.name)
                .await?;
            let network = single(&rows).filter(|network| {
                network_owner(network) == Some(&route.publisher_owner)
                    && network_bridge(network) == Some(&route.to.bridge)
            });
            let Some(network) = network else {
                fail!("DMZ publisher's network ownership changed; stale permission is refused.");
            };
            let endpoints = endpoint_ids(network);
            if endpoints.is_empty() {
                fail!("DMZ service endpoint is missing.");
            }
            let containers = self.inspect_containers(&endpoints).await?;
            let name = format!("{}_{}", route.publisher_project, route.to.name);
            let listens = |container: &Value| {
                let network = &container["NetworkSettings"]["Networks"][&name];
                label(container, SERVICE) == Some(&route.service)
                    && owner(container) == Some(&route.publisher_owner)
                    && [&network["IPAddress"], &network["GlobalIPv6Address"]]
                        .iter()
                        .any(|address| address.as_str() == Some(&route.address))
            };
            if !containers
                .as_array()
                .is_some_and(|containers| containers.iter().any(listens))
            {
                fail!(
                    "Retained DMZ address no longer belongs to the declared service; stale permission is refused."
                );
            }
            let rows = self
                .inspect_network(&route.from_project, &route.from.name)
                .await?;
            let owned = single(&rows).is_some_and(|network| {
                network_owner(network) == Some(&route.from_owner)
                    && network_bridge(network) == Some(&route.from.bridge)
            });
            if !owned {
                fail!("DMZ source network ownership changed; stale permission is refused.");
            }
        }
        Ok(())
    }
}

fn assert_network(
    network: Option<&Value>,
    plan: &NetworkPlan,
    segment: &NetworkSegment,
    present: bool,
) -> Result<()> {
    let egress = plan.is_egress(segment);
    let none = Vec::new();
    let configs = network
        .and_then(|network| network["IPAM"]["Config"].as_array())
        .unwrap_or(&none);
    if egress {
        for (subnet, ipv6) in [(&segment.ipv4, false), (&segment.ipv6, true)] {
            let gateway = segment_gateway(segment, ipv6)?;
            let planned = |config: &Value| {
                config["Subnet"] == subnet.as_str() && config["Gateway"] == gateway.as_str()
            };
            if !configs.iter().any(planned) {
                fail!("Owned Internet network gateway changed.");
            }
        }
    }
    let allocated = |subnet: &str| configs.iter().any(|config| config["Subnet"] == subnet);
    let owned = network.is_some_and(|network| {
        network["Driver"] == "bridge"
            && network["Internal"] == !egress
            && network["EnableIPv6"] == true
            && network_bridge(network) == Some(&segment.bridge)
            && network["Labels"][PROJECT] == plan.project.as_str()
            && network_owner(network) == Some(&plan.owner)
    });
    if !owned
        || !present
        || configs.len() != 2
        || !allocated(&segment.ipv4)
        || !allocated(&segment.ipv6)
    {
        fail!("Actual competition network does not match its pinned owned plan.");
    }
    Ok(())
}

/// Checks labels, privileges and attachments, and returns the container's service.
pub(super) fn verify_container(
    plan: &NetworkPlan,
    container: &Value,
    seen: &HashSet<String>,
) -> Result<String> {
    let service = label(container, SERVICE);
    let expected = service.and_then(|service| plan.services.get(service));
    let networks = container["NetworkSettings"]["Networks"].as_object();
    let host = &container["HostConfig"];
    let unprivileged = host["Privileged"] == false
        && host["NetworkMode"] != "host"
        && match &host["CapAdd"] {
            Value::Null => true,
            Value::Array(added) => added.is_empty(),
            _ => false,
        };
    let planned = match (service, expected, networks) {
        (Some(service), Some(expected), Some(networks)) => {
            let mut attached: Vec<String> = networks.keys().cloned().collect();
            let mut expected: Vec<String> = expected
                .iter()
                .map(|name| format!("{}_{name}", plan.project))
                .collect();
            sort_names(&mut attached);
            sort_names(&mut expected);
            (attached == expected && !seen.contains(service)).then_some((service, networks))
        }
        _ => None,
    };
    let owned = unprivileged && owned_by_project(container, plan);
    let Some((service, networks)) = planned.filter(|_| owned) else {
        fail!("Competition workload ownership, generation or attachments changed.");
    };
    let foreign = |name: &str| networks.contains_key(&format!("{}_{name}", plan.project));
    if plan
        .egress_segments
        .iter()
        .any(|egress| egress.service != service && foreign(&egress.segment.name))
    {
        fail!("Internet network attachment belongs to another service.");
    }
    let egress = plan
        .egress_segments
        .iter()
        .find(|egress| egress.service == service);
    if let Some(egress) = egress {
        let gateway = segment_gateway(&egress.segment, false)?;
        if host["Dns"] != serde_json::json!([gateway]) {
            fail!("Competition egress DNS must be exactly its segment gateway.");
        }
    }
    Ok(service.to_owned())
}
