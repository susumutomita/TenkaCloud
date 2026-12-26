//! The organizer's public peer registration, and what must hold about the host around it.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Read;
use std::net::{IpAddr, Ipv6Addr};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Map, Value};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{locale_compare, safe_integer, sha256_hex};

use crate::address::{Block, Ipv4Range};

const MAX_BYTES: u64 = 1024 * 1024;
/// The interface that ships with a boot-seal drop-in. A template drop-in would bind every
/// `wg-quick` instance on the host, and any other name would leave the controller sealed forever.
const INTERFACE: &str = "tcwg0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnPeer {
    pub public_key: String,
    pub event_id: String,
    pub team_id: String,
    pub ipv4: String,
    pub ipv6: String,
}

impl VpnPeer {
    pub(super) fn address(&self, ipv6: bool) -> &str {
        if ipv6 { &self.ipv6 } else { &self.ipv4 }
    }
}

/// The complete ingress policy: one team per peer, one exact address per family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnPlan {
    version: u8,
    pub interface: String,
    pub server_public_key: String,
    pub server_ipv4: String,
    pub server_ipv6: String,
    pub participant_port: u16,
    pub peers: Vec<VpnPeer>,
    /// Names the chains and seals of exactly this registration.
    #[serde(skip)]
    pub generation: String,
}

impl VpnPlan {
    pub(super) fn server(&self, ipv6: bool) -> &str {
        if ipv6 {
            &self.server_ipv6
        } else {
            &self.server_ipv4
        }
    }
    /// The server's and every peer's addresses.
    pub(super) fn identities(&self) -> impl Iterator<Item = &str> {
        let peers = self.peers.iter();
        let peers = peers.flat_map(|peer| [peer.ipv4.as_str(), peer.ipv6.as_str()]);
        [self.server_ipv4.as_str(), self.server_ipv6.as_str()]
            .into_iter()
            .chain(peers)
    }
}

fn record<'v>(value: &'v Value, allowed: &[&str]) -> Result<&'v Map<String, Value>> {
    let Some(record) = value.as_object() else {
        fail!("VPN configuration must be an object.");
    };
    if record.len() != allowed.len() || !allowed.iter().all(|key| record.contains_key(*key)) {
        fail!(
            "VPN configuration accepts public registration fields only; never supply private keys."
        );
    }
    Ok(record)
}

fn identity(value: &Value) -> Result<String> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    match value.as_str() {
        Some(text) if (1..=128).contains(&text.len()) && text.bytes().all(word) => {
            Ok(text.to_owned())
        }
        _ => fail!("Invalid VPN event/team identity."),
    }
}

fn public_key(value: &Value) -> Result<String> {
    let Some(text) = value.as_str().filter(|text| text.len() == 44) else {
        fail!("VPN requires a canonical public key.");
    };
    match STANDARD.decode(text) {
        Ok(bytes) if bytes.len() == 32 && bytes.iter().any(|byte| *byte != 0) => {
            Ok(text.to_owned())
        }
        _ => fail!("Invalid VPN public key."),
    }
}

fn address(value: &str, ipv6: bool) -> Result<String> {
    let parsed = value.parse::<IpAddr>().ok();
    match parsed.filter(|address| address.is_ipv6() == ipv6) {
        Some(IpAddr::V6(address)) => ula(address),
        Some(IpAddr::V4(_)) => {
            if !Ipv4Range::parse(&format!("{value}/32"))?.is_private() {
                fail!("VPN IPv4 identities require a dedicated private allocation.");
            }
            Ok(value.to_owned())
        }
        None => fail!("VPN peers require fixed IPv4 /32 and IPv6 /128 identities."),
    }
}

fn ula(address: Ipv6Addr) -> Result<String> {
    if !address.is_unique_local() {
        fail!("VPN IPv6 identities require a dedicated private ULA allocation.");
    }
    Ok(address.to_string())
}

fn peer(value: &Value) -> Result<VpnPeer> {
    let peer = record(value, &["publicKey", "eventId", "teamId", "ipv4", "ipv6"])?;
    let text = |name: &str| peer[name].as_str().unwrap_or_default();
    Ok(VpnPeer {
        public_key: public_key(&peer["publicKey"])?,
        event_id: identity(&peer["eventId"])?,
        team_id: identity(&peer["teamId"])?,
        ipv4: address(text("ipv4"), false)?,
        ipv6: address(text("ipv6"), true)?,
    })
}

/// Parses a public registration. Never generates keys or changes an interface.
pub fn vpn_plan(value: &Value) -> Result<VpnPlan> {
    let value = record(
        value,
        &[
            "version",
            "interface",
            "serverPublicKey",
            "serverIpv4",
            "serverIpv6",
            "participantPort",
            "peers",
        ],
    )?;
    if safe_integer(&value["version"]) != Some(1) || value["interface"] != INTERFACE {
        fail!("VPN requires the tcwg0 interface that the WireGuard seal drop-in covers.");
    }
    let port = safe_integer(&value["participantPort"]).and_then(|port| u16::try_from(port).ok());
    let Some(participant_port) = port.filter(|port| *port >= 1024) else {
        fail!("Invalid VPN participant port.");
    };
    let peers = value["peers"].as_array();
    let Some(peers) = peers.filter(|peers| (1..=100).contains(&peers.len())) else {
        fail!("VPN requires 1 through 100 explicit peer registrations.");
    };
    let mut peers = peers.iter().map(peer).collect::<Result<Vec<_>>>()?;
    peers.sort_by(|left, right| locale_compare(&left.public_key, &right.public_key));
    let text = |name: &str| value[name].as_str().unwrap_or_default();
    let mut plan = VpnPlan {
        version: 1,
        interface: INTERFACE.to_owned(),
        server_public_key: public_key(&value["serverPublicKey"])?,
        server_ipv4: address(text("serverIpv4"), false)?,
        server_ipv6: address(text("serverIpv6"), true)?,
        participant_port,
        peers,
        generation: String::new(),
    };
    let mut seen = HashSet::from([plan.server_public_key.as_str()]);
    if !plan.peers.iter().all(|peer| seen.insert(&peer.public_key))
        || !plan.identities().all(|address| seen.insert(address))
    {
        fail!("VPN peer keys and addresses must be unique and distinct from the server.");
    }
    plan.generation = sha256_hex(serde_json::to_string(&plan)?);
    Ok(plan)
}

/// The registration decides who is admitted, so only an administrator may have written it.
pub fn load_vpn_plan(path: &Path) -> Result<VpnPlan> {
    let unreadable = |error: std::io::Error| {
        Fault::internal(format!(
            "VPN registration {} could not be read: {error}",
            path.display()
        ))
    };
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    let file = options.open(path).map_err(unreadable)?;
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
        || metadata.len() > MAX_BYTES
    {
        fail!(
            "VPN registration must be a root-owned regular file, at most 1 MiB, without group/other writes."
        );
    }
    let mut text = String::new();
    file.take(MAX_BYTES)
        .read_to_string(&mut text)
        .map_err(unreadable)?;
    vpn_plan(&serde_json::from_str(&text)?)
}

/// One address or route the host already has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HostNetwork {
    pub device: Option<String>,
    pub network: String,
}

/// Anti-spoof drops and cryptokey routes must never claim an address the host reaches elsewhere.
pub(super) fn assert_host_disjoint(plan: &VpnPlan, networks: &[HostNetwork]) -> Result<()> {
    for HostNetwork { device, network } in networks {
        if device.as_ref() == Some(&plan.interface) || network == "default" {
            continue;
        }
        let Some(subnet) = Block::parse(network) else {
            fail!("Invalid host network inventory; VPN admission must remain closed.");
        };
        if subnet.prefix == 0 {
            continue;
        }
        let inside = |identity: &&str| {
            let address = identity.parse::<IpAddr>();
            address.is_ok_and(|address| subnet.contains(address))
        };
        if let Some(identity) = plan.identities().find(inside) {
            let device = device.as_deref().unwrap_or("no device");
            fail!(
                "VPN identity {identity} overlaps host network {network} on {device}; register a dedicated VPN allocation."
            );
        }
    }
    Ok(())
}

/// What WireGuard itself reports, without any private material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PeerInventory {
    pub interface: String,
    pub kind: String,
    pub public_key: String,
    pub peers: Vec<(String, Vec<String>)>,
}

/// Cryptokey routing must match the complete registration, with no broader prefix.
pub(super) fn assert_peer_inventory(plan: &VpnPlan, inventory: &PeerInventory) -> Result<()> {
    if inventory.interface != plan.interface
        || inventory.kind != "wireguard"
        || inventory.public_key != plan.server_public_key
        || inventory.peers.len() != plan.peers.len()
    {
        fail!("VPN interface identity changed; admission must remain closed.");
    }
    let mut seen = HashSet::new();
    for (key, allowed) in &inventory.peers {
        let registered = plan.peers.iter().find(|peer| peer.public_key == *key);
        let Some(registered) = registered.filter(|_| allowed.len() == 2 && seen.insert(key)) else {
            fail!("VPN peer registration changed; admission must remain closed.");
        };
        let mut actual = HashSet::new();
        for cidr in allowed {
            let Some((ip, prefix)) = cidr.split_once('/') else {
                fail!("VPN peer prefix must have one exact mask.");
            };
            let ipv6 = match ip.parse::<IpAddr>() {
                Ok(IpAddr::V4(_)) if prefix == "32" => false,
                Ok(IpAddr::V6(_)) if prefix == "128" => true,
                _ => fail!("VPN peer prefixes must be exact /32 and /128 identities."),
            };
            actual.insert(address(ip, ipv6)?);
        }
        if actual != HashSet::from([registered.ipv4.clone(), registered.ipv6.clone()]) {
            fail!("VPN peer cryptokey routing differs from its registered team identity.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpn::fixture::{key, registration};
    use serde_json::json;

    fn inventory(plan: &VpnPlan) -> PeerInventory {
        let peers = plan.peers.iter().map(|peer| {
            let allowed = vec![format!("{}/32", peer.ipv4), format!("{}/128", peer.ipv6)];
            (peer.public_key.clone(), allowed)
        });
        PeerInventory {
            interface: plan.interface.clone(),
            kind: "wireguard".to_owned(),
            public_key: plan.server_public_key.clone(),
            peers: peers.collect(),
        }
    }

    #[test]
    fn a_registration_has_one_generation_whatever_its_peer_order() {
        let mut raw = registration();
        let plan = vpn_plan(&raw).expect("plan");
        raw["peers"].as_array_mut().expect("peers").reverse();
        assert_eq!(vpn_plan(&raw).expect("plan"), plan);
        // `vpnPeerPlan` of the TypeScript host for the same registration.
        assert_eq!(
            plan.generation,
            "dabe62f24d77feba650a4b473845ea6925430d321082b478f48e1291956ec108"
        );
    }

    #[test]
    fn unreviewed_registrations_are_refused() {
        type Change = fn(&mut Value);
        let changes: [(&str, Change); 11] = [
            ("public registration fields only", |raw| {
                raw["privateKey"] = json!(key(9));
            }),
            ("public registration fields only", |raw| {
                let peer = raw["peers"][0].as_object_mut().expect("peer");
                peer.remove("teamId");
            }),
            ("Invalid VPN public key", |raw| {
                raw["serverPublicKey"] = json!(key(0));
            }),
            ("requires the tcwg0 interface", |raw| {
                raw["interface"] = json!("tcwg1");
            }),
            ("Invalid VPN participant port", |raw| {
                raw["participantPort"] = json!(80);
            }),
            ("1 through 100", |raw| raw["peers"] = json!([])),
            ("must be unique", |raw| {
                raw["peers"][1]["ipv4"] = raw["peers"][0]["ipv4"].clone();
            }),
            ("must be unique", |raw| {
                raw["peers"][1]["publicKey"] = raw["serverPublicKey"].clone();
            }),
            ("dedicated private allocation", |raw| {
                raw["peers"][0]["ipv4"] = json!("8.8.8.8");
            }),
            ("fixed IPv4 /32", |raw| {
                raw["peers"][0]["ipv6"] = json!("fd55::2%eth0");
            }),
            ("ULA allocation", |raw| {
                raw["peers"][0]["ipv6"] = json!("2001:db8::2");
            }),
        ];
        for (message, change) in changes {
            let mut raw = registration();
            change(&mut raw);
            let error = vpn_plan(&raw).expect_err(message).to_string();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn cryptokey_routes_must_be_exact_for_every_peer() {
        let plan = vpn_plan(&registration()).expect("plan");
        let actual = inventory(&plan);
        assert_eq!(assert_peer_inventory(&plan, &actual), Ok(()));
        for bad in ["10.251.0.0/24", "10.251.0.2/32/24", "10.251.0.3/32"] {
            let mut changed = actual.clone();
            changed.peers[0].1[0] = bad.to_owned();
            assert!(assert_peer_inventory(&plan, &changed).is_err(), "{bad}");
        }
        let mut missing = actual.clone();
        missing.peers.pop();
        assert!(assert_peer_inventory(&plan, &missing).is_err());
        let mut repeated = actual;
        repeated.peers[1] = repeated.peers[0].clone();
        assert!(assert_peer_inventory(&plan, &repeated).is_err());
    }

    #[test]
    fn only_an_administrator_owned_file_is_a_registration() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("event.json");
        std::fs::write(&path, registration().to_string()).expect("file");
        let mode = |mode| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("mode");
        };
        mode(0o664);
        let error = load_vpn_plan(&path).expect_err("group-writable");
        assert!(error.to_string().contains("root-owned regular file"));
        mode(0o644);
        let root = nix::unistd::getuid().is_root();
        assert_eq!(load_vpn_plan(&path).is_ok(), root);
        let link = directory.path().join("link.json");
        symlink(&path, &link).expect("link");
        assert!(load_vpn_plan(&link).is_err());
    }
}
