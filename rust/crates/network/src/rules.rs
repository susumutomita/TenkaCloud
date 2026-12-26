//! Packet rules as `iptables-save` spells them. Hosts may have these rules installed from an
//! earlier run, so their text, order and chain names are part of the retained state.

use tenkacloud_core::error::Result;
use tenkacloud_core::js::locale_compare;

use crate::plan::{NetworkPlan, NetworkSegment, lowercase_hex, segment_gateway};

pub(crate) type Rule = Vec<String>;

/// A jump or drop in a chain the guard shares with other host rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hook {
    pub parent: &'static str,
    pub rule: Rule,
}

impl Hook {
    pub fn line(&self) -> String {
        format!("-A {} {}", self.parent, self.rule.join(" "))
    }
}

macro_rules! rule {
    ($($part:expr),+ $(,)?) => { vec![$(String::from($part)),+] };
}
pub(crate) use rule;

pub(crate) const FAMILIES: [bool; 2] = [false, true];

fn subnet(segment: &NetworkSegment, ipv6: bool) -> &str {
    if ipv6 { &segment.ipv6 } else { &segment.ipv4 }
}

fn neighbor_discovery(kind: &str, interfaces: &[(&str, &str)]) -> Rule {
    let mut rule = Rule::new();
    for (direction, bridge) in interfaces {
        rule.extend(rule![*direction, *bridge]);
    }
    rule.extend(rule![
        "-p",
        "ipv6-icmp",
        "-m",
        "icmp6",
        "--icmpv6-type",
        kind,
        "-m",
        "hl",
        "--hl-eq",
        "255",
        "-j",
        "ACCEPT",
    ]);
    rule
}

/// Traffic from the plan's bridges to the host itself.
pub(crate) fn input_rules(plan: &NetworkPlan, ipv6: bool) -> Result<Vec<Rule>> {
    let mut rules = vec![rule!["-m", "comment", "--comment", plan.owner.as_str()]];
    for segment in &plan.segments {
        let gateway = segment_gateway(segment, ipv6)?;
        rules.push(rule!["-i", &segment.bridge, "-s", gateway, "-j", "DROP"]);
    }
    for segment in &plan.segments {
        let subnet = subnet(segment, ipv6);
        // Both trusted ingress and the ORIGINAL connection's reply source are bound to this
        // segment. A reply tuple from another team's bridge is not sufficient.
        if !plan.is_egress(segment) {
            rules.push(rule![
                "-i",
                &segment.bridge,
                "-s",
                subnet,
                "-m",
                "conntrack",
                "--ctstate",
                "ESTABLISHED",
                "--ctdir",
                "REPLY",
                "--ctreplsrc",
                subnet,
                "-j",
                "ACCEPT",
            ]);
        }
        if ipv6 {
            for kind in ["135", "136"] {
                rules.push(neighbor_discovery(kind, &[("-i", &segment.bridge)]));
            }
        }
    }
    rules.push(rule!["-j", "DROP"]);
    Ok(rules)
}

/// Traffic between the plan's bridges, published services and approved destinations.
pub(crate) fn forward_rules(plan: &NetworkPlan, ipv6: bool) -> Result<Vec<Rule>> {
    let mut rules = vec![rule!["-m", "comment", "--comment", plan.owner.as_str()]];
    for segment in &plan.segments {
        let gateway = segment_gateway(segment, ipv6)?;
        rules.push(rule![
            "-m",
            "conntrack",
            "--ctorigdst",
            gateway,
            "-j",
            "DROP"
        ]);
    }
    if ipv6 {
        for segment in &plan.segments {
            for kind in ["135", "136"] {
                rules.push(neighbor_discovery(
                    kind,
                    &[("-i", &segment.bridge), ("-o", &segment.bridge)],
                ));
            }
        }
    }
    for from in plan.internal_segments() {
        for to in plan.internal_segments() {
            rules.extend(connection(from, to, ipv6));
        }
    }
    let family = |address: &str| address.contains(':') == ipv6;
    let host = |address: &str| format!("{address}/{}", if ipv6 { 128 } else { 32 });
    for route in plan
        .public_routes
        .iter()
        .filter(|route| family(&route.address))
    {
        let subnet = subnet(&route.from, ipv6);
        let address = host(&route.address);
        let port = route.port.to_string();
        rules.push(rule![
            "-i",
            &route.from.bridge,
            "-o",
            &route.to.bridge,
            "-s",
            subnet,
            "-d",
            &address,
            "-p",
            "tcp",
            "-m",
            "tcp",
            "--dport",
            &port,
            "-m",
            "conntrack",
            "--ctdir",
            "ORIGINAL",
            "--ctorigsrc",
            subnet,
            "--ctorigdst",
            &address,
            "--ctorigdstport",
            &port,
            "-j",
            "ACCEPT",
        ]);
        rules.push(rule![
            "-i",
            &route.to.bridge,
            "-o",
            &route.from.bridge,
            "-s",
            &address,
            "-d",
            subnet,
            "-p",
            "tcp",
            "-m",
            "conntrack",
            "--ctstate",
            "ESTABLISHED",
            "--ctdir",
            "REPLY",
            "--ctorigsrc",
            subnet,
            "--ctorigdst",
            &address,
            "--ctorigdstport",
            &port,
            "--ctreplsrc",
            &address,
            "--ctrepldst",
            subnet,
            "-j",
            "ACCEPT",
        ]);
    }
    for route in plan
        .egress_routes
        .iter()
        .filter(|route| family(&route.address))
    {
        let subnet = subnet(&route.segment, ipv6);
        let address = host(&route.address);
        let port = route.port.to_string();
        let tuple = rule![
            "-m",
            "conntrack",
            "--ctorigsrc",
            subnet,
            "--ctorigdst",
            &address,
            "--ctorigdstport",
            &port,
        ];
        let mut request = rule![
            "-i",
            &route.segment.bridge,
            "-s",
            subnet,
            "-d",
            &address,
            "-p",
            "tcp",
            "-m",
            "tcp",
            "--dport",
            &port,
        ];
        request.extend(tuple.iter().cloned());
        request.extend(rule!["--ctdir", "ORIGINAL", "-j", "ACCEPT"]);
        rules.push(request);
        let mut reply = rule![
            "-o",
            &route.segment.bridge,
            "-s",
            &address,
            "-d",
            subnet,
            "-p",
            "tcp",
        ];
        reply.extend(tuple);
        reply.extend(rule![
            "--ctdir",
            "REPLY",
            "--ctstate",
            "ESTABLISHED",
            "--ctreplsrc",
            &address,
            "-j",
            "ACCEPT",
        ]);
        rules.push(reply);
    }
    rules.push(rule!["-j", "DROP"]);
    Ok(rules)
}

fn connection(from: &NetworkSegment, to: &NetworkSegment, ipv6: bool) -> [Rule; 2] {
    let (source, target) = (subnet(from, ipv6), subnet(to, ipv6));
    [
        rule![
            "-i",
            &from.bridge,
            "-o",
            &to.bridge,
            "-m",
            "conntrack",
            "--ctdir",
            "ORIGINAL",
            "--ctorigsrc",
            source,
            "--ctorigdst",
            target,
            "-j",
            "ACCEPT",
        ],
        rule![
            "-i",
            &to.bridge,
            "-o",
            &from.bridge,
            "-m",
            "conntrack",
            "--ctdir",
            "REPLY",
            "--ctstate",
            "ESTABLISHED",
            "--ctorigsrc",
            source,
            "--ctorigdst",
            target,
            "-j",
            "ACCEPT",
        ],
    ]
}

/// The jumps that send every packet of the plan's bridges through its own chains.
pub(crate) fn hooks(plan: &NetworkPlan, ipv6: bool) -> Vec<Hook> {
    let forward = if ipv6 { "FORWARD" } else { "DOCKER-USER" };
    let jump = |parent, direction: &str, bridge: &str, chain: &str| Hook {
        parent,
        rule: rule![direction, bridge, "-j", chain],
    };
    plan.segments
        .iter()
        .flat_map(|NetworkSegment { bridge, .. }| {
            [
                jump("INPUT", "-i", bridge, &plan.input_chain),
                jump(forward, "-i", bridge, &plan.forward_chain),
                jump(forward, "-o", bridge, &plan.forward_chain),
            ]
        })
        .collect()
}

pub(crate) fn quarantine_marker(plan: &NetworkPlan) -> String {
    plan.owner
        .replacen("tc-isolation-v1:", "tc-quarantine-v1:", 1)
}

/// Drops ahead of every admission rule. They need no chain, so they work while nothing else does.
pub(crate) fn quarantine_hooks(plan: &NetworkPlan) -> Vec<Hook> {
    let marker = quarantine_marker(plan);
    let positions = [("INPUT", "-i"), ("FORWARD", "-i"), ("FORWARD", "-o")];
    let mut hooks = Vec::with_capacity(plan.segments.len() * positions.len());
    for segment in &plan.segments {
        for (parent, direction) in positions {
            let rule = rule![
                direction,
                &segment.bridge,
                "-m",
                "comment",
                "--comment",
                &marker,
                "-j",
                "DROP",
            ];
            hooks.push(Hook { parent, rule });
        }
    }
    hooks
}

pub(crate) fn lines(text: &str) -> Vec<&str> {
    text.split('\n').filter(|line| !line.is_empty()).collect()
}

/// The rules of an `iptables -S` listing, without chain declarations.
pub(crate) fn appended(listing: &str) -> Vec<&str> {
    let mut rules = lines(listing);
    rules.retain(|line| line.starts_with("-A "));
    rules
}

fn hex(text: &str, length: usize) -> bool {
    text.len() == length && lowercase_hex(text)
}

fn chain(name: &str, prefix: &str) -> bool {
    let name = name.strip_prefix(prefix);
    let identity =
        name.and_then(|name| name.strip_suffix("_I").or_else(|| name.strip_suffix("_F")));
    identity.is_some_and(|identity| hex(identity, 16))
}

fn workload_bridge(name: &str) -> bool {
    let digest = name
        .strip_prefix("tci")
        .or_else(|| name.strip_prefix("tce"));
    digest.is_some_and(|digest| hex(digest, 12))
}

pub(crate) fn vpn_interface(name: &str) -> bool {
    name.strip_prefix("tcwg").is_some_and(|name| {
        (1..=10).contains(&name.len())
            && name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            })
    })
}

fn marker(text: &str, prefix: &str) -> bool {
    let text = text.strip_prefix('"').unwrap_or(text);
    let text = text.strip_suffix('"').unwrap_or(text);
    text.strip_prefix(prefix)
        .is_some_and(|digest| hex(digest, 64))
}

/// A drop that keeps the VPN closed, or keeps its peer addresses off every other interface.
pub(crate) fn is_vpn_seal(line: &str) -> bool {
    let address = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.' | b'/'))
    };
    let tokens: Vec<&str> = line.split(' ').collect();
    let [
        "-A",
        "INPUT" | "FORWARD",
        scope @ ..,
        "-m",
        "comment",
        "--comment",
        comment,
        "-j",
        "DROP",
    ] = tokens.as_slice()
    else {
        return false;
    };
    marker(comment, "tc-vpn-seal-v1:")
        && match scope {
            ["-i" | "-o", interface] => vpn_interface(interface),
            ["!", "-i", interface, "-s", source] | ["-s", source, "!", "-i", interface] => {
                vpn_interface(interface) && address(source)
            }
            _ => false,
        }
}

pub(crate) fn is_vpn_admission(line: &str) -> bool {
    let tokens: Vec<&str> = line.split(' ').collect();
    matches!(
        tokens.as_slice(),
        ["-A", "INPUT" | "FORWARD" | "DOCKER-USER", "-i" | "-o", interface, "-j", target]
            if vpn_interface(interface) && chain(target, "TCV_")
    )
}

/// Only the exact drops of workload bridges count as part of the closed prefix.
pub(crate) fn is_quarantine(line: &str) -> bool {
    let tokens: Vec<&str> = line.split(' ').collect();
    matches!(
        tokens.as_slice(),
        ["-A", "INPUT" | "FORWARD" | "DOCKER-USER", "-i" | "-o", bridge, "-m", "comment", "--comment", comment, "-j", "DROP"]
            if workload_bridge(bridge) && marker(comment, "tc-quarantine-v1:")
    )
}

/// Whether a rule belongs to the drops that must stay ahead of all admission rules.
pub(crate) fn is_closure(line: &str) -> bool {
    is_vpn_seal(line) || is_quarantine(line)
}

/// Any environment's admission jump, or the VPN's.
pub(crate) fn is_admission(line: &str) -> bool {
    let tokens: Vec<&str> = line.split(' ').collect();
    is_vpn_admission(line)
        || matches!(
            tokens.as_slice(),
            ["-A", "INPUT" | "FORWARD" | "DOCKER-USER", "-i" | "-o", bridge, "-j", target]
                if workload_bridge(bridge) && chain(target, "TCI_")
        )
}

/// A rule's clauses in one order and spelling. Tolerates how `iptables` prints a rule back, and
/// never changes the sequence of rules.
pub(crate) fn fingerprint(rule: &str) -> String {
    let mut tokens: Vec<&str> = Vec::new();
    let mut rest = rule;
    while let Some(first) = rest.chars().next() {
        let quoted = rest.strip_prefix('"');
        if let Some((token, after)) = quoted.and_then(|text| text.split_once('"')) {
            tokens.push(token);
            rest = after;
        } else if first == '"' || first.is_whitespace() {
            rest = &rest[first.len_utf8()..];
        } else {
            let end = rest.find(|character: char| character == '"' || character.is_whitespace());
            let (token, after) = rest.split_at(end.unwrap_or(rest.len()));
            tokens.push(token);
            rest = after;
        }
    }
    let mut clauses: Vec<String> = tokens
        .chunks(2)
        .map(|clause| {
            let value = clause.get(1).copied().unwrap_or_default();
            let value = value
                .strip_suffix("/32")
                .or_else(|| value.strip_suffix("/128"))
                .unwrap_or(value);
            format!("{}={value}", clause[0])
        })
        .collect();
    clauses.sort_by(|left, right| locale_compare(left, right));
    clauses.join("|")
}

/// The rule of an `-A <chain> <rule>` line.
pub(crate) fn rule_text(line: &str) -> &str {
    line.splitn(3, ' ').nth(2).unwrap_or_default()
}

/// The input of one atomic `iptables-restore --noflush` transaction.
pub(crate) fn transaction(commands: &[String]) -> String {
    format!("*filter\n{}\nCOMMIT\n", commands.join("\n"))
}
