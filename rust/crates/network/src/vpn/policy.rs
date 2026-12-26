//! The forwarding rules and kernel leases of one snapshot of verified environments. Pure: the
//! caller supplies admissions it has just verified.

use std::net::IpAddr;

use indexmap::IndexMap;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::{locale_compare, sha256_hex};

use super::PROOF_MILLISECONDS;
use super::registration::{VpnPeer, VpnPlan};
use crate::address::Block;
use crate::plan::{NetworkPlan, NetworkSegment, PublicRoute, segment_gateway, valid_owner};
use crate::rules::{Rule, rule};

const RULE_LIMIT: usize = 2048;
const MAX_RUNTIMES: usize = 40;

/// One running environment and when the guard last proved its isolation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnAdmission {
    pub job_id: String,
    pub event_id: String,
    pub team_id: String,
    pub plan: NetworkPlan,
    pub unit_generation: String,
    pub verified_at: i64,
    pub gateway_port: Option<u16>,
}

/// Peer addresses the kernel forgets by itself when the proof behind them expires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lease {
    pub name: String,
    pub owners: Vec<String>,
    pub addresses: Vec<String>,
    pub ipv6: bool,
    pub expires_at: i64,
}

impl Lease {
    /// Computed immediately before each insertion; reusing a plan must never extend a proof.
    pub fn timeout(&self, now: i64) -> Option<i64> {
        let remaining = self.expires_at - now;
        (remaining <= PROOF_MILLISECONDS)
            .then_some(remaining / 1000)
            .filter(|seconds| *seconds >= 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ForwardPolicy {
    pub ipv4: Vec<Rule>,
    pub ipv6: Vec<Rule>,
    pub leases: Vec<Lease>,
}

impl ForwardPolicy {
    pub fn rules(&self, ipv6: bool) -> &[Rule] {
        if ipv6 { &self.ipv6 } else { &self.ipv4 }
    }
}

fn subnet(segment: &NetworkSegment, ipv6: bool) -> &str {
    if ipv6 { &segment.ipv6 } else { &segment.ipv4 }
}

fn in_subnet(address: &str, cidr: &str) -> Result<bool> {
    let (Some(block), Ok(address)) = (Block::parse(cidr), address.parse::<IpAddr>()) else {
        fail!("Invalid owned VPN destination subnet.");
    };
    Ok(block.contains(address))
}

/// Refuses a snapshot with any foreign runtime, then keeps the ones whose proof still counts.
fn active(runtimes: &[VpnAdmission], now: i64) -> Result<Vec<&VpnAdmission>> {
    if runtimes.len() > MAX_RUNTIMES || now < 0 {
        fail!("Invalid bounded VPN admission snapshot.");
    }
    let mut projects = Vec::with_capacity(runtimes.len());
    for runtime in runtimes {
        let plan = &runtime.plan;
        if plan.project != format!("tch-{}", runtime.job_id.to_lowercase())
            || plan.event_id != runtime.event_id
            || plan.generation != runtime.unit_generation
            || !valid_owner(&plan.owner)
            || runtime.verified_at > now
            || projects.contains(&&plan.project)
        {
            fail!("VPN runtime ownership or generation changed.");
        }
        projects.push(&plan.project);
    }
    Ok(runtimes
        .iter()
        .filter(|runtime| now - runtime.verified_at < PROOF_MILLISECONDS)
        .collect())
}

fn assert_disjoint_peers(config: &VpnPlan, runtimes: &[VpnAdmission]) -> Result<()> {
    let segments = runtimes.iter().flat_map(|runtime| &runtime.plan.segments);
    for segment in segments {
        for address in config.identities() {
            if in_subnet(address, subnet(segment, address.contains(':')))? {
                fail!("VPN overlay overlaps an owned workload network.");
            }
        }
    }
    Ok(())
}

struct Target<'a> {
    bridge: &'a str,
    destination: &'a str,
    port: Option<u16>,
}

/// Both directions of the connections one peer may open to one target.
fn flow(config: &VpnPlan, peer: &VpnPeer, lease: &Lease, target: &Target<'_>) -> [Rule; 2] {
    let address = peer.address(lease.ipv6);
    let port = target.port.map(|port| port.to_string());
    let with_port = |name: &str| match &port {
        Some(port) => rule![name, port],
        None => Rule::new(),
    };
    let tcp = if port.is_some() {
        rule!["-p", "tcp"]
    } else {
        Rule::new()
    };
    let common = [
        rule!["-m", "conntrack", "--ctorigsrc", address],
        rule!["--ctorigdst", target.destination],
        with_port("--ctorigdstport"),
    ]
    .concat();
    let leased = |direction: &str| {
        rule![
            "-m",
            "set",
            "--match-set",
            &lease.name,
            direction,
            "-j",
            "ACCEPT"
        ]
    };
    let request = [
        rule!["-i", &config.interface, "-o", target.bridge],
        rule!["-s", address, "-d", target.destination],
        tcp.clone(),
        with_port("--dport"),
        common.clone(),
        rule!["--ctdir", "ORIGINAL"],
        leased("src"),
    ];
    let reply = [
        rule!["-i", target.bridge, "-o", &config.interface],
        rule!["-s", target.destination, "-d", address],
        tcp,
        with_port("--sport"),
        common,
        rule!["--ctdir", "REPLY", "--ctstate", "ESTABLISHED"],
        leased("dst"),
    ];
    [request.concat(), reply.concat()]
}

struct Compiler<'a> {
    config: &'a VpnPlan,
    active: Vec<&'a VpnAdmission>,
    now: i64,
    leases: IndexMap<String, Lease>,
}

impl<'a> Compiler<'a> {
    fn lease(
        &mut self,
        source: &VpnAdmission,
        target: &VpnAdmission,
        peers: &[&VpnPeer],
        ipv6: bool,
    ) -> Result<Option<Lease>> {
        let expires_at = source.verified_at.min(target.verified_at) + PROOF_MILLISECONDS;
        if (expires_at - self.now) / 1000 < 1 {
            return Ok(None);
        }
        let mut owners = vec![source.plan.owner.clone(), target.plan.owner.clone()];
        owners.sort_by(|left, right| locale_compare(left, right));
        owners.dedup();
        let mut addresses: Vec<String> = peers
            .iter()
            .map(|peer| peer.address(ipv6).to_owned())
            .collect();
        addresses.sort_by(|left, right| locale_compare(left, right));
        let identity = sha256_hex(format!(
            "{}/{}/{}",
            self.config.generation, source.plan.owner, target.plan.owner
        ));
        let lease = Lease {
            name: format!("TCV_{}_{}", &identity[..16], if ipv6 { 6 } else { 4 }),
            owners,
            addresses,
            ipv6,
            expires_at,
        };
        if self
            .leases
            .get(&lease.name)
            .is_some_and(|existing| *existing != lease)
        {
            fail!("Conflicting VPN admission lease identity.");
        }
        self.leases.insert(lease.name.clone(), lease.clone());
        Ok(Some(lease))
    }

    /// The admitted environment that publishes `route` to this runtime, if there still is one.
    fn publisher(
        &self,
        runtime: &VpnAdmission,
        route: &PublicRoute,
        ipv6: bool,
    ) -> Result<Option<&'a VpnAdmission>> {
        if route.from_project != runtime.plan.project
            || route.from_owner != runtime.plan.owner
            || route.address.contains(':') != ipv6
        {
            return Ok(None);
        }
        let publisher = self.active.iter().copied().find(|candidate| {
            candidate.plan.project == route.publisher_project
                && candidate.plan.owner == route.publisher_owner
                && candidate.event_id == runtime.event_id
        });
        let Some(publisher) = publisher else {
            return Ok(None);
        };
        let target = subnet(&route.to, ipv6);
        let admitted = publisher.plan.segments.iter().any(|segment| {
            segment.name == route.to.name
                && segment.bridge == route.to.bridge
                && subnet(segment, ipv6) == target
        });
        if !admitted {
            fail!("VPN public service no longer has an admitted publisher.");
        }
        if route.port == 0
            || !in_subnet(&route.address, target)?
            || route.address == segment_gateway(&route.to, ipv6)?
        {
            fail!("Invalid owned VPN public endpoint.");
        }
        Ok(Some(publisher))
    }

    fn runtime_rules(&mut self, runtime: &VpnAdmission, ipv6: bool) -> Result<Vec<Rule>> {
        let config = self.config;
        let peers: Vec<&VpnPeer> = config
            .peers
            .iter()
            .filter(|peer| peer.event_id == runtime.event_id && peer.team_id == runtime.team_id)
            .collect();
        if peers.is_empty() {
            return Ok(Vec::new());
        }
        let Some(own) = self.lease(runtime, runtime, &peers, ipv6)? else {
            return Ok(Vec::new());
        };
        let mut rules = Vec::new();
        for segment in &runtime.plan.segments {
            let target = Target {
                bridge: &segment.bridge,
                destination: subnet(segment, ipv6),
                port: None,
            };
            for peer in &peers {
                rules.extend(flow(config, peer, &own, &target));
            }
        }
        for route in &runtime.plan.public_routes {
            let Some(publisher) = self.publisher(runtime, route, ipv6)? else {
                continue;
            };
            let Some(lease) = self.lease(runtime, publisher, &peers, ipv6)? else {
                continue;
            };
            let target = Target {
                bridge: &route.to.bridge,
                destination: &route.address,
                port: Some(route.port),
            };
            for peer in &peers {
                rules.extend(flow(config, peer, &lease, &target));
            }
        }
        Ok(rules)
    }

    fn family(&mut self, ipv6: bool) -> Result<Vec<Rule>> {
        let mut rules = vec![rule![
            "-m",
            "conntrack",
            "--ctstate",
            "INVALID",
            "-j",
            "DROP"
        ]];
        let active = self.active.clone();
        for segment in active.iter().flat_map(|runtime| &runtime.plan.segments) {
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
        for runtime in active {
            rules.extend(self.runtime_rules(runtime, ipv6)?);
            if rules.len() > RULE_LIMIT {
                fail!("VPN rule budget exceeded before native mutation.");
            }
        }
        rules.push(rule!["-j", "DROP"]);
        Ok(rules)
    }
}

pub(super) fn forward_policy(
    config: &VpnPlan,
    runtimes: &[VpnAdmission],
    now: i64,
) -> Result<ForwardPolicy> {
    let active = active(runtimes, now)?;
    assert_disjoint_peers(config, runtimes)?;
    let mut compiler = Compiler {
        config,
        active,
        now,
        leases: IndexMap::new(),
    };
    Ok(ForwardPolicy {
        ipv4: compiler.family(false)?,
        ipv6: compiler.family(true)?,
        leases: compiler.leases.into_values().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{PlanSource, PublicEndpoint, Publisher, network_plan, shared_network_plan};
    use crate::vpn::fixture::{key, registration};
    use crate::vpn::registration::vpn_plan;
    use serde_json::{Value, json};

    fn config() -> VpnPlan {
        vpn_plan(&registration()).expect("registration")
    }

    fn runtime(name: &str, team: &str, ipv4: &str, verified_at: i64) -> VpnAdmission {
        let subnets = [("default".to_owned(), ipv4.to_owned())];
        let source = PlanSource {
            compose_text: "services:\n  web:\n    networks: [default]\n",
            definition: name,
            event_id: Some("event"),
            egress: &[],
        };
        let subnets = subnets.into_iter().collect();
        let plan = network_plan(&format!("tch-{name}"), &subnets, Some(source)).expect("plan");
        VpnAdmission {
            job_id: name.to_owned(),
            event_id: "event".to_owned(),
            team_id: team.to_owned(),
            unit_generation: plan.generation.clone(),
            plan,
            verified_at,
            gateway_port: None,
        }
    }

    fn publishing(source: &VpnAdmission, target: &VpnAdmission, address: &str) -> VpnAdmission {
        let endpoint = PublicEndpoint {
            service: "web".to_owned(),
            segment: target.plan.segments[0].clone(),
            addresses: vec![address.to_owned()],
            port: 8080,
        };
        let publisher = Publisher {
            plan: &target.plan,
            endpoints: vec![endpoint],
        };
        let plan = shared_network_plan(&source.plan, &[publisher], &[&source.plan]);
        VpnAdmission {
            plan: plan.expect("shared plan"),
            ..source.clone()
        }
    }

    fn accepts(rules: &[Rule]) -> Vec<String> {
        let rules = rules.iter().map(|rule| rule.join(" "));
        rules.filter(|rule| rule.ends_with("ACCEPT")).collect()
    }

    #[test]
    fn an_empty_snapshot_forwards_nothing_in_either_family() {
        let policy = forward_policy(&config(), &[], 1000).expect("policy");
        assert!(policy.leases.is_empty());
        for ipv6 in [false, true] {
            assert!(accepts(policy.rules(ipv6)).is_empty());
            assert_eq!(policy.rules(ipv6).last(), Some(&rule!["-j", "DROP"]));
        }
    }

    #[test]
    fn a_team_reaches_only_its_own_bridge_and_only_with_its_own_tuple() {
        let own = runtime("one", "alpha", "10.240.0.0/28", 1000);
        let other = runtime("two", "beta", "10.240.0.16/28", 1000);
        let policy = forward_policy(&config(), &[own.clone(), other], 1000).expect("policy");
        let rules = accepts(&policy.ipv4);
        assert_eq!(rules.len(), 4);
        let bridge = &own.plan.segments[0].bridge;
        let lease = &policy.leases[0].name;
        // `vpnForwardPolicy` of the TypeScript host for the same admission.
        assert_eq!(
            rules[0],
            format!(
                "-i tcwg0 -o {bridge} -s 10.251.0.2 -d 10.240.0.0/28 -m conntrack --ctorigsrc 10.251.0.2 --ctorigdst 10.240.0.0/28 --ctdir ORIGINAL -m set --match-set {lease} src -j ACCEPT"
            )
        );
        assert_eq!(
            rules[1],
            format!(
                "-i {bridge} -o tcwg0 -s 10.240.0.0/28 -d 10.251.0.2 -m conntrack --ctorigsrc 10.251.0.2 --ctorigdst 10.240.0.0/28 --ctdir REPLY --ctstate ESTABLISHED -m set --match-set {lease} dst -j ACCEPT"
            )
        );
        assert!(!rules.iter().any(|rule| rule.contains("10.251.0.4")));
        assert_eq!(policy.ipv4.last(), Some(&rule!["-j", "DROP"]));
    }

    #[test]
    fn leases_end_with_the_older_proof_and_never_become_permanent() {
        let config = config();
        let own = [runtime("one", "alpha", "10.240.0.0/28", 1000)];
        let leases = |now| {
            forward_policy(&config, &own, now)
                .map(|policy| policy.leases)
                .expect("policy")
        };
        assert!(
            leases(60_000)
                .iter()
                .all(|lease| lease.timeout(60_000) == Some(1))
        );
        assert!(leases(60_001).is_empty() && leases(61_000).is_empty());
        assert!(forward_policy(&config, &own, 999).is_err());
        let lease = &leases(1000)[0];
        assert_eq!(lease.timeout(31_000), Some(30));
        for now in [60_001, 61_000, 0, 999] {
            assert_eq!(lease.timeout(now), None, "{now}");
        }
    }

    #[test]
    fn only_a_current_publication_admits_another_team() {
        let config = config();
        let own = runtime("one", "alpha", "10.240.0.0/28", 1000);
        let publisher = runtime("two", "beta", "10.240.0.16/28", 500);
        let exposed = publishing(&own, &publisher, "10.240.0.18");
        let rules = |runtimes: &[VpnAdmission], now| {
            let policy = forward_policy(&config, runtimes, now).expect("policy");
            let mut rules = accepts(&policy.ipv4);
            rules.retain(|rule| rule.contains("10.240.0.18"));
            (rules, policy.leases)
        };
        let (grants, leases) = rules(&[exposed.clone(), publisher.clone()], 1000);
        assert_eq!(grants.len(), 2);
        for rule in &grants {
            assert!(rule.contains("-p tcp") && rule.contains("--ctorigdstport 8080"));
            assert!(rule.contains(&publisher.plan.segments[0].bridge));
        }
        assert!(
            leases
                .iter()
                .any(|lease| { lease.owners.len() == 2 && lease.timeout(1000) == Some(59) })
        );
        assert!(rules(&[own, publisher.clone()], 1000).0.is_empty());
        assert!(rules(&[exposed, publisher], 60_500).0.is_empty());
    }

    #[test]
    fn opposite_publications_have_their_own_leases() {
        let one = runtime("one", "alpha", "10.240.0.0/28", 1000);
        let two = runtime("two", "beta", "10.240.0.16/28", 1000);
        let runtimes = [
            publishing(&one, &two, "10.240.0.18"),
            publishing(&two, &one, "10.240.0.2"),
        ];
        let policy = forward_policy(&config(), &runtimes, 1000).expect("policy");
        let mut leases = policy.leases;
        leases.retain(|lease| lease.owners.len() == 2);
        assert_eq!(leases.len(), 2);
        assert_ne!(leases[0].name, leases[1].name);
    }

    #[test]
    fn overlapping_changed_and_repeated_runtimes_are_refused() {
        let config = config();
        let own = runtime("one", "alpha", "10.240.0.0/28", 1000);
        let changed = VpnAdmission {
            unit_generation: "changed".to_owned(),
            ..own.clone()
        };
        let overlapping = runtime("overlap", "alpha", "10.251.0.0/28", 1000);
        for runtimes in [vec![changed], vec![own.clone(), own], vec![overlapping]] {
            assert!(forward_policy(&config, &runtimes, 1000).is_err());
        }
    }

    #[test]
    fn the_rule_budget_is_checked_before_anything_is_installed() {
        let mut raw = registration();
        raw["peers"] = (2..102_u8)
            .map(|index| {
                json!({
                    "publicKey": key(index), "eventId": "event", "teamId": "alpha",
                    "ipv4": format!("10.251.0.{index}"), "ipv6": format!("fd55::{index:x}"),
                })
            })
            .collect::<Vec<Value>>()
            .into();
        let config = vpn_plan(&raw).expect("registration");
        let runtimes: Vec<VpnAdmission> = (0..12)
            .map(|index| {
                let subnet = format!("10.240.0.{}/28", index * 16);
                runtime(&format!("job-{index}"), "alpha", &subnet, 1000)
            })
            .collect();
        let error = forward_policy(&config, &runtimes, 1000).expect_err("budget");
        assert!(error.to_string().contains("VPN rule budget exceeded"));
    }
}
