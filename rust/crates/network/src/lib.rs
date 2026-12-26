//! Isolated competition networks, their Linux firewall guard, and the WireGuard ingress.
//!
//! Every environment owns its bridges by name, address and label. Nothing here adopts, changes or
//! removes a network or rule that this controller did not derive itself.

mod address;
mod command;
mod compose;
mod control;
mod guard;
mod host;
#[cfg(test)]
mod machine;
mod plan;
mod publication;
mod relay;
mod rules;
mod subnets;
mod system;
#[cfg(test)]
mod tests;
mod vpn;

pub use command::{Command, CommandFailure, CommandRunner, DOCKER_SOCKET, NativeCommands};
pub use compose::{
    assert_egress_compose, assert_internet_access_unavailable, egress_compose_source,
    isolated_compose,
};
pub use control::NetworkGuard;
pub use host::{DockerSocket, HostView, InterfaceAddress, NativeHost};
pub use plan::{
    EgressRoute, EgressSegment, NetworkPlan, NetworkSegment, PlanSource, PublicEndpoint,
    PublicRoute, Publisher, assert_no_network_overlap, egress_network_name, is_network_overlap,
    network_plan, retained_public_plan, segment_gateway, shared_network_plan,
};
pub use publication::{
    NetworkPublicService, PublicationSurface, assert_public_service_separation,
    normalize_public_services,
};
pub use relay::{RelayBinding, RelayRequest, RelayTarget};
pub use subnets::{
    InventoryError, NetworkSubnets, allocate_network_subnets, apply_network_subnets,
    occupied_docker_subnets, parse_docker_network_pool,
};
pub use vpn::{
    VpnAdmission, VpnIngress, VpnPeer, VpnPlan, VpnProof, is_vpn_policy_revoked, load_vpn_plan,
    vpn_plan,
};
