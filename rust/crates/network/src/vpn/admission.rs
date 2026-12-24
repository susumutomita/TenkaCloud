//! Whether one connection comes from the peer registered for the authenticated team.

use std::net::IpAddr;

use tenkacloud_core::error::{Fault, Result, refuse_as};

use super::PROOF_MILLISECONDS;
use super::registration::{PeerInventory, VpnPeer, VpnPlan, assert_peer_inventory};
use tenkacloud_core::fail;

/// That the whole registration matched the kernel at one moment. Holds no key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnProof {
    pub(super) generation: String,
    pub(super) verified_at: i64,
}

impl VpnProof {
    pub(super) fn new(plan: &VpnPlan, inventory: &PeerInventory, now: i64) -> Result<Self> {
        if now < 0 {
            fail!("Invalid VPN verification time.");
        }
        assert_peer_inventory(plan, inventory)?;
        Ok(Self {
            generation: plan.generation.clone(),
            verified_at: now,
        })
    }
    pub(super) fn is_fresh(&self, now: i64) -> bool {
        (self.verified_at..self.verified_at + PROOF_MILLISECONDS).contains(&now)
    }
}

/// Only the socket's own peer is an identity; forwarded headers never are. A dual-stack listener
/// reports IPv4 peers in mapped notation.
fn socket_peer<'p>(plan: &'p VpnPlan, socket_address: &str) -> Option<&'p VpnPeer> {
    let address = socket_address.parse::<IpAddr>().ok()?;
    let address = address.to_canonical().to_string();
    plan.peers
        .iter()
        .find(|peer| address == peer.ipv4 || address == peer.ipv6)
}

/// Checked when a request is dispatched and at every terminal heartbeat, after authentication.
pub(super) fn authorize(
    plan: &VpnPlan,
    proof: Option<&VpnProof>,
    socket_address: &str,
    event_id: &str,
    team_id: &str,
    now: i64,
) -> Result<(), Fault> {
    let proven =
        proof.is_some_and(|proof| proof.generation == plan.generation && proof.is_fresh(now));
    let admitted = socket_peer(plan, socket_address)
        .is_some_and(|peer| peer.event_id == event_id && peer.team_id == team_id);
    if proven && admitted {
        return Ok(());
    }
    Err(refuse_as(
        403,
        "VPN peer is not admitted for this event/team. Ask the organizer to verify the public peer registration.",
        "vpn_peer_not_admitted",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpn::fixture::registration;
    use crate::vpn::registration::vpn_plan;

    fn proof(plan: &VpnPlan) -> VpnProof {
        VpnProof {
            generation: plan.generation.clone(),
            verified_at: 1000,
        }
    }

    #[test]
    fn both_socket_families_identify_the_same_team() {
        let plan = vpn_plan(&registration()).expect("plan");
        let proof = proof(&plan);
        for address in [
            "10.251.0.2",
            "::ffff:10.251.0.2",
            "fd55::2",
            "FD55:0:0:0:0:0:0:2",
        ] {
            let admitted = authorize(&plan, Some(&proof), address, "event", "alpha", 1000);
            assert_eq!(admitted, Ok(()), "{address}");
        }
    }

    #[test]
    fn a_team_key_never_crosses_its_peer_event_or_proof() {
        let plan = vpn_plan(&registration()).expect("plan");
        let proof = proof(&plan);
        for (address, event, team) in [
            ("10.251.0.2", "event", "beta"),
            ("10.251.0.4", "event", "alpha"),
            ("127.0.0.1", "event", "alpha"),
            ("fd55::2%eth0", "event", "alpha"),
        ] {
            let error = authorize(&plan, Some(&proof), address, event, team, 1000)
                .expect_err("another identity");
            assert_eq!(error.kind(), "vpn_peer_not_admitted");
        }
        let at = |proof, now| authorize(&plan, proof, "10.251.0.2", "event", "alpha", now);
        assert_eq!(at(Some(&proof), 60_999), Ok(()));
        assert!(at(None, 1000).is_err());
        assert!(at(Some(&proof), 61_000).is_err());
        assert!(at(Some(&proof), 999).is_err());
        let changed = VpnProof {
            generation: "changed".to_owned(),
            ..proof.clone()
        };
        assert!(at(Some(&changed), 1000).is_err());
    }
}
