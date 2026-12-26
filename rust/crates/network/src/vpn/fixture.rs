//! A synthetic registration, and a pretend host on which its interface is up.

use std::rc::Rc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::{VpnIngress, VpnPlan};
use crate::command::Command;
use crate::machine::{Machine, plain_plan};

pub(super) fn key(byte: u8) -> String {
    STANDARD.encode([byte; 32])
}

pub(super) fn registration() -> Value {
    json!({
        "version": 1,
        "interface": "tcwg0",
        "serverPublicKey": key(1),
        "serverIpv4": "10.251.0.1",
        "serverIpv6": "fd55::1",
        "participantPort": 5175,
        "peers": [
            {"publicKey": key(2), "eventId": "event", "teamId": "alpha", "ipv4": "10.251.0.2", "ipv6": "fd55::2"},
            {"publicKey": key(3), "eventId": "event", "teamId": "beta", "ipv4": "10.251.0.3", "ipv6": "fd55::3"},
            {"publicKey": key(4), "eventId": "other", "teamId": "alpha", "ipv4": "10.251.0.4", "ipv6": "fd55::4"},
        ],
    })
}

/// A registration with one peer, so that every rule count is small.
pub(super) fn single() -> Value {
    let mut registration = registration();
    let peers = registration["peers"].as_array_mut().expect("peers");
    peers.truncate(1);
    registration
}

/// What `wg` and `systemctl` report while the registration is in force.
pub(super) fn tunnel(plan: &VpnPlan, call: &Command) -> Option<Result<String, String>> {
    let has = |word: &str| call.args.iter().any(|argument| argument == word);
    let answer = match call.program.as_str() {
        "wg" if has("public-key") => plan.server_public_key.clone(),
        "wg" => {
            let peers = plan.peers.iter();
            let peers = peers
                .map(|peer| format!("{}\t{}/32 {}/128", peer.public_key, peer.ipv4, peer.ipv6));
            peers.collect::<Vec<_>>().join("\n")
        }
        "systemctl" if has("is-active") => "active".to_owned(),
        "systemctl" => "docker.service tenkacloud-vpn-seal@tcwg0.service".to_owned(),
        _ => return None,
    };
    Some(Ok(answer))
}

pub(super) fn machine(plan: &VpnPlan) -> Machine {
    let machine = Machine::new(plain_plan());
    let address = |cidr: &str| {
        let (local, prefix) = cidr.split_once('/').expect("cidr");
        json!({"local": local, "prefixlen": prefix.parse::<u8>().expect("prefix")})
    };
    let link = |name: &str, kind: &str, addresses: [String; 2]| {
        let addresses = addresses.map(|cidr| address(&cidr));
        json!({"ifname": name, "linkinfo": {"info_kind": kind}, "addr_info": addresses})
    };
    let own = [
        format!("{}/32", plan.server_ipv4),
        format!("{}/128", plan.server_ipv6),
    ];
    let mut routes = vec![
        json!({"dst": "default", "gateway": "192.168.1.1", "dev": "eth0"}),
        json!({"dst": "192.168.1.0/24", "dev": "eth0"}),
        json!({"type": "local", "dst": "127.0.0.0/8", "dev": "lo"}),
        json!({"type": "broadcast", "dst": "192.168.1.255", "dev": "eth0"}),
        json!({"dst": "fe80::/64", "dev": "eth0"}),
        json!({"type": "multicast", "dst": "ff00::/8", "dev": "eth0"}),
    ];
    let identities = plan.identities();
    routes.extend(identities.map(|address| json!({"dst": address, "dev": "tcwg0"})));
    {
        let mut state = machine.state();
        state.routes = routes;
        state.addresses = vec![
            link("lo", "", ["127.0.0.1/8", "::1/128"].map(str::to_owned)),
            link(
                "eth0",
                "",
                ["192.168.1.10/24", "fe80::10/64"].map(str::to_owned),
            ),
            link("tcwg0", "wireguard", own),
        ];
    }
    let plan = plan.clone();
    machine.answer(move |call| tunnel(&plan, call));
    machine
}

pub(super) fn ingress(machine: &Machine, plan: &VpnPlan) -> VpnIngress {
    VpnIngress::native(plan.clone(), Rc::new(machine.guard()))
}
