use serde_json::{Value, json};
use tenkacloud_core::internet_access::InternetRequest;

use crate::compose::egress_compose_source;
use crate::control::NetworkGuard;
use crate::machine::{Machine, plain_plan};
use crate::plan::{
    EgressRoute, EgressSegment, NetworkPlan, PlanSource, PublicRoute, network_plan, segment_gateway,
};
use crate::subnets::allocate_network_subnets;

fn fixture() -> (Machine, NetworkGuard, NetworkPlan) {
    with(plain_plan())
}
fn with(plan: NetworkPlan) -> (Machine, NetworkGuard, NetworkPlan) {
    let machine = Machine::new(plan.clone());
    let guard = machine.guard();
    (machine, guard, plan)
}
fn refused<T: std::fmt::Debug>(result: tenkacloud_core::error::Result<T>, message: &str) {
    let error = result.expect_err(message).to_string();
    assert!(error.contains(message), "{error}");
}
fn restores(machine: &Machine) -> usize {
    let state = machine.state();
    let calls = state.calls.iter();
    calls
        .filter(|call| call.program.ends_with("-restore"))
        .count()
}

#[tokio::test]
async fn both_families_install_once_before_the_bridge_exists() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    assert_eq!(restores(&machine), 2);
    guard.install(&plan).await.expect("adopt");
    assert_eq!(restores(&machine), 2);
    let state = machine.state();
    let mut calls = state.calls.iter();
    assert!(
        calls.all(|call| !call.program.ends_with("-restore")
            || call.args.contains(&"--noflush".to_owned()))
    );
}

#[tokio::test]
async fn an_unsupported_host_is_refused_without_a_change() {
    type Change = fn(&mut crate::machine::State);
    let cases: [(&str, Change); 7] = [
        ("28.4.x", |state| state.version = "27.5.0".to_owned()),
        ("28.4.x", |state| state.version = "29.0.0".to_owned()),
        ("28.4.x", |state| state.version = "garbage".to_owned()),
        ("28.4.x", |state| state.rootless = true),
        ("already be enabled", |state| state.bridge_filter = false),
        ("Remote Docker", |state| {
            state.endpoint = "unix:///tmp/proxy.sock".to_owned();
        }),
        ("Remote Docker", |state| state.socket_trusted = false),
    ];
    for (message, change) in cases {
        let (machine, guard, plan) = fixture();
        change(&mut machine.state());
        refused(guard.install(&plan).await, message);
        assert_eq!(machine.mutations(), 0);
        let state = machine.state();
        let privileged = |program: &str| matches!(program, "sudo" | "sysctl" | "modprobe");
        assert!(!state.calls.iter().any(|call| privileged(&call.program)));
    }
}

#[tokio::test]
async fn a_failed_family_never_admits_and_keeps_the_installed_drops() {
    let (machine, guard, plan) = fixture();
    machine.answer(|call| (call.program == "ip6tables-restore").then(|| Err("no IPv6".to_owned())));
    refused(guard.install(&plan).await, "ip6tables-restore");
    let closed = format!("-A {} -j DROP", plan.input_chain);
    assert_eq!(
        machine.chain(false, &plan.input_chain).last(),
        Some(&closed)
    );
    machine.state().present = true;
    assert!(guard.audit(&plan).await.is_err());
}

#[tokio::test]
async fn changed_rules_and_displaced_hooks_are_never_adopted() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    machine.state().present = true;
    guard.audit(&plan).await.expect("audit");
    let foreign = "-A INPUT -j ACCEPT".to_owned();
    machine.edit(false, "INPUT", |rules| rules.insert(0, foreign));
    refused(guard.audit(&plan).await, "precedes");
    machine.edit(false, "INPUT", |rules| drop(rules.remove(0)));
    let accept = format!("-A {} -j ACCEPT", plan.forward_chain);
    machine.edit(true, &plan.forward_chain, |rules| rules.push(accept));
    refused(guard.audit(&plan).await, "guard changed");
    machine.edit(true, &plan.forward_chain, |rules| drop(rules.pop()));
    machine.edit(false, &plan.forward_chain, |rules| {
        let accept = rules.iter().position(|rule| rule.ends_with("ACCEPT"));
        rules.swap(1, accept.expect("accept"));
    });
    refused(guard.audit(&plan).await, "rule order changed");
}

#[tokio::test]
async fn foreign_rules_before_stopped_hooks_are_not_repaired_over() {
    for plan in [plain_plan(), egress_plan()] {
        let (machine, guard, plan) = with(plan);
        machine.state().routes.clear();
        guard.install(&plan).await.expect("install");
        machine.state().present = !plan.egress_segments.is_empty();
        let foreign = "-A DOCKER-USER -i eth9 -j ACCEPT".to_owned();
        machine.edit(false, "DOCKER-USER", |rules| rules.insert(0, foreign));
        let before = restores(&machine);
        refused(guard.install(&plan).await, "no longer precedes");
        assert_eq!(restores(&machine), before);
    }
}

#[tokio::test]
async fn removal_waits_for_the_bridge_and_is_repeatable() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    guard.quarantine(&plan).await.expect("quarantine");
    machine.state().present = true;
    refused(guard.remove(&plan).await, "still exist");
    assert!(machine.has_chain(false, &plan.input_chain));
    machine.state().present = false;
    for _ in 0..2 {
        guard.remove(&plan).await.expect("remove");
    }
    for ipv6 in [false, true] {
        assert!(!machine.has_chain(ipv6, &plan.input_chain));
        assert!(machine.chain(ipv6, "INPUT").is_empty());
    }
    let docker = ["-A FORWARD -j DOCKER-USER"];
    assert_eq!(machine.chain(false, "FORWARD"), docker);
    assert!(machine.chain(true, "FORWARD").is_empty());
}

#[tokio::test]
async fn admissions_bind_both_ends_and_follow_the_gateway_drops() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    let segment = &plan.segments[0];
    for (ipv6, subnet) in [(false, &segment.ipv4), (true, &segment.ipv6)] {
        let gateway = segment_gateway(segment, ipv6).expect("gateway");
        let input = machine.chain(ipv6, &plan.input_chain);
        let from_gateway = format!("-i {} -s {gateway} -j DROP", segment.bridge);
        assert!(input[1].ends_with(&from_gateway), "{}", input[1]);
        assert!(input.iter().any(|rule| {
            rule.contains(&format!("-i {} -s {subnet}", segment.bridge))
                && rule.contains(&format!("--ctreplsrc {subnet}"))
        }));
        let forward = machine.chain(ipv6, &plan.forward_chain);
        let to_gateway = format!("--ctorigdst {gateway} -j DROP");
        assert!(forward[1].ends_with(&to_gateway), "{}", forward[1]);
        let mut accepts = forward
            .iter()
            .filter(|rule| rule.ends_with("-j ACCEPT") && !rule.contains("ipv6-icmp"));
        assert!(accepts.all(|rule| {
            rule.contains(" -i ")
                && rule.contains(" -o ")
                && rule.contains(&format!("--ctorigsrc {subnet}"))
                && rule.contains(&format!("--ctorigdst {subnet}"))
        }));
    }
}

#[tokio::test]
async fn a_quarantine_leads_even_when_docker_and_its_hook_are_broken() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    {
        let mut state = machine.state();
        state.present = true;
        state.daemon_available = false;
        let foreign = "-A FORWARD ! -i unrelated0 -j ACCEPT".to_owned();
        state.tables[0].insert("FORWARD".to_owned(), vec![foreign]);
        state.calls.clear();
    }
    for _ in 0..2 {
        guard.quarantine(&plan).await.expect("quarantine");
    }
    assert!(
        !machine
            .state()
            .calls
            .iter()
            .any(|call| call.program == "docker")
    );
    for ipv6 in [false, true] {
        let forward = machine.chain(ipv6, "FORWARD");
        let drops = |rule: &String| rule.contains("tc-quarantine-v1:") && rule.ends_with("DROP");
        assert!(forward[..2].iter().all(drops));
        assert_eq!(forward.iter().filter(|rule| drops(rule)).count(), 2);
    }
    machine.state().daemon_available = true;
    refused(guard.preflight().await, "DOCKER-USER");
}

#[tokio::test]
async fn a_failed_quarantine_family_still_closes_the_other() {
    let (machine, guard, plan) = fixture();
    machine.answer(|call| (call.program == "ip6tables-restore").then(|| Err("no IPv6".to_owned())));
    refused(guard.quarantine(&plan).await, "every family");
    assert!(machine.chain(false, "FORWARD")[0].contains("tc-quarantine-v1:"));
}

#[tokio::test]
async fn an_emergency_never_touches_a_bridge_it_did_not_derive() {
    let (machine, guard, mut plan) = fixture();
    plan.segments[0].bridge = "docker0".to_owned();
    refused(guard.quarantine(&plan).await, "controller ledger scope");
    assert!(machine.state().calls.is_empty());
}

#[tokio::test]
async fn only_a_stopped_environment_leaves_its_quarantine() {
    let (machine, guard, plan) = fixture();
    guard.install(&plan).await.expect("install");
    guard.quarantine(&plan).await.expect("quarantine");
    machine.state().present = true;
    guard.install(&plan).await.expect("adopt");
    refused(guard.audit(&plan).await, "remains quarantined");
    machine.state().running = true;
    refused(guard.reset_stopped(&plan).await, "must be stopped");
    assert!(machine.chain(false, "FORWARD")[0].contains("tc-quarantine-v1:"));
    machine.state().running = false;
    guard.reset_stopped(&plan).await.expect("reset");
    guard.audit(&plan).await.expect("audit");
}

#[tokio::test]
async fn endpoints_need_one_declared_attachment() {
    let (machine, guard, mut plan) = fixture();
    let session = guard.direct_session();
    let direct = crate::guard::Guard::new(&session);
    refused(
        direct.endpoints(&plan, "db", 8080).await,
        "Invalid declared",
    );
    plan.services.insert(
        "web".to_owned(),
        vec!["front".to_owned(), "back".to_owned()],
    );
    refused(direct.endpoints(&plan, "web", 8080).await, "exactly one");
    assert!(machine.state().calls.is_empty());
}

#[tokio::test]
async fn shutdown_refuses_a_container_it_cannot_identify() {
    let (machine, guard, plan) = fixture();
    let labels = json!([{"Config": {"Labels": {
        "com.docker.compose.project": plan.project,
        "tenkacloud.isolation.owner": plan.owner,
        "tenkacloud.isolation.generation": plan.generation,
        "com.docker.compose.service": "undeclared",
    }}}]);
    machine.answer(move |call| match call.args[0].as_str() {
        "ps" => Some(Ok("abcdef123456".to_owned())),
        "inspect" => Some(Ok(labels.to_string())),
        _ => None,
    });
    refused(guard.stop_owned(&plan).await, "identity");
    assert_eq!(machine.mutations(), 0);
}

fn egress_plan() -> NetworkPlan {
    let subnets = [("outbound".to_owned(), "10.240.0.0/28".to_owned())];
    let source = PlanSource {
        compose_text: "services: {}",
        definition: "pinned-egress-fixture",
        event_id: None,
        egress: &[],
    };
    let subnets = subnets.into_iter().collect();
    let base = network_plan("tch-egress-guard", &subnets, Some(source)).expect("plan");
    let mut segment = base.segments[0].clone();
    segment.bridge = segment.bridge.replace("tci", "tce");
    let route = |request_id: &str, address: &str| EgressRoute {
        request_id: request_id.to_owned(),
        service: "app".to_owned(),
        segment: segment.clone(),
        address: address.to_owned(),
        port: 443,
    };
    NetworkPlan {
        services: [("app".to_owned(), vec![segment.name.clone()])].into(),
        segments: vec![segment.clone()],
        egress_routes: vec![
            route("upstream", "8.8.8.8"),
            route("ipv6", "2606:4700:4700::1111"),
        ],
        egress_segments: vec![EgressSegment {
            segment: segment.clone(),
            service: "app".to_owned(),
        }],
        ..base
    }
}

#[tokio::test]
async fn approved_destinations_get_exact_tuples_and_nothing_else() {
    let (machine, guard, plan) = with(egress_plan());
    guard.install(&plan).await.expect("install");
    let segment = &plan.segments[0];
    let chain = &plan.forward_chain;
    for (ipv6, address, subnet) in [
        (false, "8.8.8.8/32", &segment.ipv4),
        (true, "2606:4700:4700::1111/128", &segment.ipv6),
    ] {
        let rules = machine.chain(ipv6, chain);
        let accepts: Vec<&String> = rules
            .iter()
            .filter(|rule| rule.ends_with("-j ACCEPT") && rule.contains("-p tcp"))
            .collect();
        let bridge = &segment.bridge;
        assert_eq!(
            accepts,
            [
                &format!(
                    "-A {chain} -i {bridge} -s {subnet} -d {address} -p tcp -m tcp --dport 443 -m conntrack --ctorigsrc {subnet} --ctorigdst {address} --ctorigdstport 443 --ctdir ORIGINAL -j ACCEPT"
                ),
                &format!(
                    "-A {chain} -o {bridge} -s {address} -d {subnet} -p tcp -m conntrack --ctorigsrc {subnet} --ctorigdst {address} --ctorigdstport 443 --ctdir REPLY --ctstate ESTABLISHED --ctreplsrc {address} -j ACCEPT"
                ),
            ]
        );
        assert_eq!(rules.last(), Some(&format!("-A {chain} -j DROP")));
        let input = machine.chain(ipv6, &plan.input_chain);
        assert!(!input.iter().any(|rule| rule.contains("ESTABLISHED")));
        let mut accepted = input.iter().chain(&rules);
        assert!(!accepted.any(|rule| rule.ends_with("ACCEPT") && rule.contains("port 53")));
    }
    guard.quarantine(&plan).await.expect("quarantine");
}

#[tokio::test]
async fn a_destination_that_becomes_local_is_refused_everywhere() {
    type Change = fn(&mut crate::machine::State, &str);
    let route: Change = |state, range| state.routes = vec![json!({"dst": range})];
    let interface: Change = |state, range| state.interfaces = vec![range.parse().expect("address")];
    let docker: Change = |state, range| {
        let network = ("foreign".to_owned(), json!([{"Subnet": range}]));
        state.foreign_networks = vec![network];
    };
    let (ipv4, ipv6) = ("8.8.8.8", "2606:4700:4700::1111");
    for (change, address, range) in [
        (interface, ipv4, "8.8.8.8"),
        (route, ipv4, "8.8.8.0/24"),
        (route, ipv4, "8.8.0.0/16"),
        (route, ipv4, "8.8.8.8/32"),
        (docker, ipv4, "8.8.8.0/24"),
        (interface, ipv6, "2606:4700:4700::1111"),
        (route, ipv6, "2606:4700::/32"),
        (route, ipv6, "2606:4700:4700::1111/128"),
        (docker, ipv6, "2606:4700:4700::/64"),
    ] {
        let (machine, guard, plan) = with(egress_plan());
        guard.install(&plan).await.expect("install");
        change(&mut machine.state(), range);
        let message = format!(
            "Internet destination {address} overlaps a protected host, LAN/VPN or Docker address."
        );
        let target = [address.to_owned()];
        refused(guard.assert_internet_targets(&target).await, &message);
        refused(guard.install(&plan).await, &message);
        refused(guard.audit(&plan).await, &message);
    }
}

#[tokio::test]
async fn revoked_destinations_lose_their_established_flows() {
    let (machine, guard, plan) = with(egress_plan());
    guard.install(&plan).await.expect("install");
    machine.state().present = true;
    let revoked = NetworkPlan {
        egress_routes: Vec::new(),
        ..plan.clone()
    };
    let session = guard.direct_session();
    let direct = crate::guard::Guard::new(&session);
    direct.update(&revoked, &plan).await.expect("update");
    let granted = |machine: &Machine| {
        [false, true].iter().any(|ipv6| {
            let rules = machine.chain(*ipv6, &plan.forward_chain);
            rules.iter().any(|rule| rule.contains("--ctorigdstport"))
        })
    };
    assert!(!granted(&machine));
    refused(guard.remove(&revoked).await, "still exist");
    // A stopped runtime whose approval was revoked meanwhile starts with the drops only.
    direct.update(&plan, &revoked).await.expect("update");
    assert!(granted(&machine));
    guard.install(&revoked).await.expect("adopt");
    assert!(!granted(&machine));
}

#[tokio::test]
async fn default_routes_outside_the_main_table_block_internet_access_only() {
    for (ipv6, expected) in [(false, vec![]), (true, vec!["192.168.1.0/24".to_owned()])] {
        let (machine, guard, _) = with(egress_plan());
        machine.answer(move |call| {
            let family = call.args.contains(&"-6".to_owned());
            (call.program == "ip" && family == ipv6)
                .then(|| Ok(json!([{"dst": "default", "dev": "wg0", "table": 51820}]).to_string()))
        });
        assert_eq!(guard.occupied_routes(None).await, Ok(expected));
        refused(
            guard.assert_internet_targets(&["8.8.8.8".to_owned()]).await,
            "outside the main routing table",
        );
    }
}

#[tokio::test]
async fn the_docker_subnet_inventory_retries_only_a_vanished_network() {
    for vanished in [false, true] {
        let (machine, guard, _) = with(egress_plan());
        let (mut listings, mut inspections) = (0, 0);
        machine.answer(move |call| {
            let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
            match args.as_slice() {
                ["network", "ls", ..] => {
                    listings += 1;
                    let gone = vanished && listings > 1;
                    Some(Ok(if gone { "two" } else { "one\ntwo" }.to_owned()))
                }
                ["network", "inspect", names @ ..] => {
                    inspections += 1;
                    if inspections == 1 {
                        return Some(Err("inspection failed".to_owned()));
                    }
                    assert_eq!(names, ["two"]);
                    let row = json!([{"IPAM": {"Config": [{"Subnet": "10.250.0.0/24"}]}}]);
                    Some(Ok(row.to_string()))
                }
                _ => None,
            }
        });
        let result = guard.assert_internet_targets(&["8.8.8.8".to_owned()]).await;
        assert_eq!(result.is_ok(), vanished);
    }
}

#[tokio::test]
async fn malformed_docker_subnets_are_an_error_and_null_ones_are_not() {
    let target = ["172.17.0.2".to_owned()];
    let (machine, guard, _) = with(egress_plan());
    let network = |name: &str, config: Value| (name.to_owned(), config);
    machine.state().foreign_networks = vec![
        network("bridge", json!([{"Subnet": "172.17.0.0/16"}])),
        network("host", Value::Null),
    ];
    guard.assert_internet_targets(&[]).await.expect("inventory");
    refused(guard.assert_internet_targets(&target).await, "overlaps");
    for config in [json!({}), json!("invalid"), json!(0)] {
        machine.state().foreign_networks = vec![network("bridge", config)];
        refused(
            guard.assert_internet_targets(&[]).await,
            "Invalid Docker subnet inventory",
        );
    }
}

#[tokio::test]
async fn published_services_get_one_match_module_per_rule() {
    let subnets = [("default", "10.240.0.0/28"), ("public", "10.240.1.0/28")];
    let subnets = subnets.map(|(name, subnet)| (name.to_owned(), subnet.to_owned()));
    let base = network_plan("tch-dmz-exact", &subnets.into_iter().collect(), None).expect("plan");
    let (from, to) = (&base.segments[0], &base.segments[1]);
    for (ipv6, address, bits, source) in [
        (false, "10.240.1.2", 32, &from.ipv4),
        (true, "fd33:1234::2", 128, &from.ipv6),
    ] {
        let route = PublicRoute {
            from: from.clone(),
            to: to.clone(),
            address: address.to_owned(),
            port: 8080,
            service: "web".to_owned(),
            publisher_project: base.project.clone(),
            publisher_owner: base.owner.clone(),
            from_project: base.project.clone(),
            from_owner: base.owner.clone(),
        };
        let plan = NetworkPlan {
            public_routes: vec![route],
            ..base.clone()
        };
        let (machine, guard, plan) = with(plan);
        guard.install(&plan).await.expect("install");
        let (chain, target) = (&plan.forward_chain, format!("{address}/{bits}"));
        let mut rules = machine.chain(ipv6, chain);
        rules.retain(|rule| rule.contains("--ctorigdstport 8080"));
        assert_eq!(
            rules,
            [
                format!(
                    "-A {chain} -i {} -o {} -s {source} -d {target} -p tcp -m tcp --dport 8080 -m conntrack --ctdir ORIGINAL --ctorigsrc {source} --ctorigdst {target} --ctorigdstport 8080 -j ACCEPT",
                    from.bridge, to.bridge
                ),
                format!(
                    "-A {chain} -i {} -o {} -s {target} -d {source} -p tcp -m conntrack --ctstate ESTABLISHED --ctdir REPLY --ctorigsrc {source} --ctorigdst {target} --ctorigdstport 8080 --ctreplsrc {target} --ctrepldst {source} -j ACCEPT",
                    to.bridge, from.bridge
                ),
            ]
        );
    }
}

/// What Docker would report for the two services of an environment with one approved destination.
struct Workload {
    containers: Value,
    endpoints: Vec<&'static str>,
    default_gateway: Option<&'static str>,
}

#[tokio::test]
async fn internet_attachments_belong_to_one_service_with_its_own_gateway() {
    let text = "services:\n  app:\n    image: synthetic\n  db:\n    image: synthetic\n";
    let request = InternetRequest {
        id: "upstream".to_owned(),
        service: "app".to_owned(),
        destination: "8.8.8.8".to_owned(),
        port: 443,
        purpose: "Synthetic".to_owned(),
    };
    let authored = egress_compose_source(text, &["app".to_owned()]).expect("compose");
    let subnets = allocate_network_subnets(&authored, "10.240.0.0/24", &[]).expect("subnets");
    let source = PlanSource {
        compose_text: &authored,
        definition: "pinned",
        event_id: None,
        egress: &[request],
    };
    let plan = network_plan("tch-egress-inventory", &subnets, Some(source)).expect("plan");
    let (machine, guard, plan) = with(plan);
    guard.install(&plan).await.expect("install");
    machine.state().present = true;
    let segment = plan.egress_segments[0].segment.clone();
    let ids = ["aaaaaaaaaaaa", "bbbbbbbbbbbb"];
    let containers = plan
        .services
        .iter()
        .zip(ids)
        .map(|((service, networks), id)| {
            let networks = networks.iter();
            let networks = networks.map(|name| (format!("{}_{name}", plan.project), json!({})));
            let dns = if service == "app" {
                json!(["10.240.0.17"])
            } else {
                Value::Null
            };
            json!({
                "Id": id,
                "Config": {"Labels": {
                    "com.docker.compose.project": plan.project,
                    "com.docker.compose.service": service,
                    "tenkacloud.isolation.owner": plan.owner,
                    "tenkacloud.isolation.generation": plan.generation,
                }},
                "HostConfig": {"Privileged": false, "Dns": dns},
                "State": {"Running": true},
                "NetworkSettings": {
                    "SandboxKey": format!("/var/run/docker/netns/{id}"),
                    "Networks": serde_json::Map::from_iter(networks),
                },
            })
        });
    let workload = std::sync::Arc::new(std::sync::Mutex::new(Workload {
        containers: Value::from_iter(containers),
        endpoints: vec![ids[0]],
        default_gateway: None,
    }));
    let (shared, inventory) = (workload.clone(), Machine::new(plan.clone()));
    inventory.state().present = true;
    machine.answer(move |call| {
        let workload = shared.lock().expect("workload");
        let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["ps", ..] => Some(Ok(ids.join("\n"))),
            ["inspect", ..] => Some(Ok(workload.containers.to_string())),
            ["network", "inspect", name] => {
                let mut row = inventory.state().network(name).ok()?;
                let endpoints = workload.endpoints.iter();
                let endpoints = endpoints.map(|id| ((*id).to_owned(), json!({})));
                row["Containers"] = Value::Object(serde_json::Map::from_iter(endpoints));
                Some(Ok(json!([row]).to_string()))
            }
            [namespace, ..] if call.program == "nsenter" => {
                let planned = segment_gateway(&segment, args.contains(&"-6")).ok()?;
                let gateway = workload.default_gateway.unwrap_or(&planned);
                let route = json!([{"dst": "default", "gateway": gateway}]);
                let own = namespace.ends_with(ids[0]);
                Some(Ok(if own { route } else { json!([]) }.to_string()))
            }
            _ => None,
        }
    });
    let change = |change: &dyn Fn(&mut Workload)| change(&mut workload.lock().expect("workload"));
    guard.audit(&plan).await.expect("audit");
    for endpoints in [vec![], ids.to_vec(), vec![ids[1]]] {
        change(&|workload| workload.endpoints.clone_from(&endpoints));
        refused(
            guard.audit(&plan).await,
            "exactly its owned service container",
        );
    }
    change(&|workload| workload.endpoints = vec![ids[0]]);
    let app = plan.services.get_index_of("app").expect("app");
    for dns in [
        json!(null),
        json!([]),
        json!(["8.8.8.8"]),
        json!(["10.240.0.17", "8.8.8.8"]),
    ] {
        change(&|workload| workload.containers[app]["HostConfig"]["Dns"] = dns.clone());
        refused(guard.audit(&plan).await, "exactly its segment gateway");
    }
    change(&|workload| workload.containers[app]["HostConfig"]["Dns"] = json!(["10.240.0.17"]));
    guard.audit(&plan).await.expect("audit");
    change(&|workload| workload.default_gateway = Some("10.241.0.1"));
    refused(guard.audit(&plan).await, "default gateway");
    change(&|workload| {
        workload.default_gateway = None;
        let name = format!("{}_{}", plan.project, plan.egress_segments[0].segment.name);
        workload.containers[1 - app]["NetworkSettings"]["Networks"][name] = json!({});
    });
    refused(guard.audit(&plan).await, "attachments changed");
    let mut forged = plan.clone();
    let network = plan.egress_segments[0].segment.name.clone();
    forged.services["db"].push(network);
    refused(guard.audit(&forged).await, "belongs to another service");
}

/// One running container on two owned networks, whose namespace routes are kept as installed.
async fn reply_fixture(broken_readback: bool) -> (Machine, NetworkGuard, NetworkPlan) {
    let subnets = [
        ("lab", "10.240.0.0/28"),
        ("workshop-host", "10.240.0.16/28"),
    ];
    let subnets = subnets.map(|(name, subnet)| (name.to_owned(), subnet.to_owned()));
    let source = PlanSource {
        compose_text: "services:\n  workbench:\n    networks: [lab, workshop-host]\n",
        definition: "workbench-fixture",
        event_id: Some("event"),
        egress: &[],
    };
    let plan = network_plan("tch-reply", &subnets.into_iter().collect(), Some(source));
    let (machine, guard, plan) = with(plan.expect("plan"));
    guard.install(&plan).await.expect("install");
    machine.state().present = true;
    let owned = plan.clone();
    let mut installed: Vec<(String, String, String)> = Vec::new();
    machine.answer(move |call| {
        let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
        let last = *args.last()?;
        let ipv6 = args.contains(&"-6");
        let segments = owned.segments.iter().enumerate();
        let mut attached = segments.map(|(index, segment)| {
            let address = if ipv6 {
                segment.ipv6.replace("::/64", "::2")
            } else {
                format!("10.240.0.{}", index * 16 + 2)
            };
            (segment, address, format!("eth{index}"))
        });
        if call.program != "nsenter" {
            return match args.as_slice() {
                ["ps", ..] => Some(Ok("000000000001".to_owned())),
                ["-j", "address", "show", "dev", _] => Some(Ok("[{}]".to_owned())),
                ["inspect", ..] => {
                    // Docker's order puts the later network first; the choice must be by name.
                    let networks = owned.segments.iter().enumerate().rev();
                    let networks = networks.map(|(index, segment)| {
                        let endpoint = json!({
                            "IPAddress": format!("10.240.0.{}", index * 16 + 2),
                            "GlobalIPv6Address": segment.ipv6.replace("::/64", "::2"),
                        });
                        (format!("{}_{}", owned.project, segment.name), endpoint)
                    });
                    Some(Ok(json!([{
                        "Id": "000000000001",
                        "Config": {"Labels": {
                            "com.docker.compose.project": owned.project,
                            "com.docker.compose.service": "workbench",
                            "tenkacloud.isolation.owner": owned.owner,
                            "tenkacloud.isolation.generation": owned.generation,
                        }},
                        "HostConfig": {"Privileged": false, "CapAdd": []},
                        "State": {"Running": true, "Pid": 43},
                        "NetworkSettings": {
                            "SandboxKey": "/var/run/docker/netns/000000000001",
                            "Networks": serde_json::Map::from_iter(networks),
                        },
                    }])
                    .to_string()))
                }
                _ => None,
            };
        }
        if args[1] == "readlink" {
            return Some(Ok("net:[2]".to_owned()));
        }
        let after = |word: &str| {
            let position = args.iter().position(|argument| *argument == word)?;
            args.get(position + 1)
                .map(|argument| (*argument).to_owned())
        };
        if args.contains(&"show") {
            return Some(Ok("[]".to_owned()));
        }
        if let Some(destination) = after("replace") {
            let address = destination.split_once('/')?.0.to_owned();
            installed.push((address, after("via")?, after("dev")?));
            return Some(Ok(String::new()));
        }
        let gateway = attached
            .find(|(segment, ..)| segment_gateway(segment, ipv6).is_ok_and(|text| text == last));
        let route = match gateway {
            Some((_, address, device)) => json!([{"dev": device, "prefsrc": address}]),
            None => {
                let (_, gateway, device) = installed.iter().find(|route| route.0 == last)?;
                let device = if broken_readback { "eth9" } else { device };
                json!([{"gateway": gateway, "dev": device}])
            }
        };
        Some(Ok(route.to_string()))
    });
    (machine, guard, plan)
}

#[tokio::test]
async fn vpn_replies_leave_through_the_first_network_by_name() {
    let (machine, guard, plan) = reply_fixture(false).await;
    let session = guard.direct_session();
    let direct = crate::guard::Guard::new(&session);
    let peers = ["10.251.240.2", "fd55:240::2"].map(str::to_owned);
    direct
        .route_vpn_replies(&plan, &peers)
        .await
        .expect("routes");
    let routes: Vec<String> = machine
        .state()
        .calls
        .iter()
        .filter(|call| call.args.contains(&"replace".to_owned()))
        .map(|call| call.args[call.args.len() - 6..].join(" "))
        .collect();
    let lab = &plan.segments[0];
    let gateway = |ipv6| segment_gateway(lab, ipv6).expect("gateway");
    assert_eq!(
        routes,
        [
            format!("replace 10.251.240.2/32 via {} dev eth0", gateway(false)),
            format!("replace fd55:240::2/128 via {} dev eth0", gateway(true)),
        ]
    );
    let before = machine.mutations();
    let network = ["0.0.0.0/0".to_owned()];
    refused(direct.route_vpn_replies(&plan, &network).await, "Invalid");
    assert_eq!(machine.mutations(), before);
}

#[tokio::test]
async fn a_vpn_reply_route_must_read_back_as_installed() {
    let (_machine, guard, plan) = reply_fixture(true).await;
    let session = guard.direct_session();
    let direct = crate::guard::Guard::new(&session);
    refused(
        direct
            .route_vpn_replies(&plan, &["10.251.240.2".to_owned()])
            .await,
        "readback did not match",
    );
}
