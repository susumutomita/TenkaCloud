//! Allocation, plans, generated compositions and the ordering of guard operations. Addresses are
//! synthetic and never contacted.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::internet_access::InternetRequest;
use tokio::sync::oneshot;

use crate::control::{NetworkGuard, publish_deadline, runtimes_deadline};
use crate::machine::{Machine, plain_plan};
use crate::*;

const POOL: &str = "10.240.0.0/16";
const SMALL_POOL: &str = "10.240.0.0/24";
const DEFAULT: &str = "services:\n  app:\n    image: sample\n";
const SPLIT: &str = "services:\n  app:\n    image: sample\n    networks: [front, back]\n  db:\n    image: sample\n    networks: [back]\nnetworks:\n  front: {}\n  back:\n    internal: true\n";
const WEB_DB: &str =
    "services:\n  web:\n    image: sample\n    restart: always\n  db:\n    image: sample\n";

fn refused<T: std::fmt::Debug>(result: Result<T>, message: &str) {
    let error = result.expect_err(message).to_string();
    assert!(error.contains(message), "{error}");
}
fn yaml(text: &str) -> Value {
    let document = tenkacloud_yaml::parse(text).and_then(|document| document.value());
    document.expect(text).to_json()
}
fn subnets(entries: &[(&str, &str)]) -> NetworkSubnets {
    let entries = entries.iter();
    entries
        .map(|(name, subnet)| ((*name).to_owned(), (*subnet).to_owned()))
        .collect()
}
fn plan(project: &str, subnet: &str, source: Option<(&str, &str)>) -> Result<NetworkPlan> {
    let source = source.map(|(compose_text, definition)| PlanSource {
        compose_text,
        definition,
        event_id: Some("same-event"),
        egress: &[],
    });
    network_plan(project, &subnets(&[("default", subnet)]), source)
}

#[test]
fn a_pool_is_an_aligned_private_range_of_a_reviewed_size() {
    assert_eq!(parse_docker_network_pool(POOL).as_deref(), Ok(POOL));
    for pool in [
        "0.0.0.0/0",
        "8.8.8.0/24",
        "10.240.0.1/16",
        "10.240.0.0/8",
        "10.240.0.0/28",
        "10.999.0.0/16",
        "::/64",
    ] {
        assert!(parse_docker_network_pool(pool).is_err(), "{pool}");
    }
}

#[test]
fn allocated_subnets_are_never_reused() {
    let first = allocate_network_subnets(SPLIT, POOL, &[]).expect("subnets");
    let occupied: Vec<String> = first.values().cloned().collect();
    let second = allocate_network_subnets(DEFAULT, POOL, &occupied).expect("subnets");
    assert!(!occupied.contains(&second["default"]));
    let applied = yaml(&apply_network_subnets(SPLIT, &first).expect("compose"));
    assert_eq!(applied["services"], yaml(SPLIT)["services"]);
    let back = json!({"internal": true, "ipam": {"config": [{"subnet": first["back"]}]}});
    assert_eq!(applied["networks"]["back"], back);

    let full = [POOL.to_owned()];
    refused(
        allocate_network_subnets(DEFAULT, POOL, &full),
        "no free compact subnets",
    );
    let mut retained = Vec::new();
    for _ in 0..16 {
        let next = allocate_network_subnets(DEFAULT, SMALL_POOL, &retained);
        retained.extend(next.expect("subnets").into_values());
    }
    refused(
        allocate_network_subnets(DEFAULT, SMALL_POOL, &retained),
        "Retained work was not removed",
    );
}

#[test]
fn a_retained_allocation_must_still_fit_its_problem() {
    let apply =
        |text: &str, entries: &[(&str, &str)]| apply_network_subnets(text, &subnets(entries));
    let subnet = "10.240.0.0/28";
    refused(apply(SPLIT, &[("extra", subnet)]), "does not match");
    refused(
        apply(SPLIT, &[("front", subnet), ("back", subnet)]),
        "overlapping",
    );
    refused(apply(DEFAULT, &[("default", "8.8.8.0/28")]), "Invalid");
    let named = format!("{DEFAULT}networks:\n  default:\n    name: shared\n");
    refused(apply(&named, &[("default", subnet)]), "project-owned");
}

#[tokio::test]
async fn the_docker_inventory_only_reads_and_never_shows_diagnostics() {
    let machine = Machine::new(plain_plan());
    machine.answer(move |call| match call.args[1].as_str() {
        "ls" => Some(Ok("0123456789ab".to_owned())),
        _ => Some(Ok(json!([{"Subnet": POOL}]).to_string())),
    });
    let occupied = occupied_docker_subnets(&machine, &[]).await;
    assert_eq!(occupied, Ok(vec![POOL.to_owned()]));
    let calls: Vec<String> = machine
        .state()
        .calls
        .iter()
        .map(|call| call.args.join(" "))
        .collect();
    let inspect = "network inspect --format {{json .IPAM.Config}} 0123456789ab";
    assert_eq!(calls, ["network ls --quiet", inspect]);
    for (listing, message) in [
        (Ok("bad-id"), "invalid"),
        (Err("private detail"), "could not be read"),
    ] {
        let listing = listing.map(str::to_owned).map_err(str::to_owned);
        machine.answer(move |_| Some(listing.clone()));
        let error = occupied_docker_subnets(&machine, &[]).await;
        let error = error.expect_err("inventory").to_string();
        assert!(error.contains(message), "{error}");
        assert!(!error.contains("private detail"));
    }
    machine.answer(|_| Some(Err("Cannot connect to the Docker daemon".to_owned())));
    let unavailable = InventoryError::Docker {
        daemon_unavailable: true,
    };
    let result = occupied_docker_subnets(&machine, &[]).await;
    assert_eq!(result, Err(unavailable));
}

#[test]
fn plan_identities_are_stable_and_bound_to_project_and_definition() {
    let make = |project: &str, definition: &str| {
        plan(project, "10.240.0.0/28", Some((WEB_DB, definition))).expect("plan")
    };
    let first = make("tch-job-a", "edition-a");
    assert_eq!(first, make("tch-job-a", "edition-a"));
    assert_eq!(first.segments[0].bridge.len(), 15);
    assert!(first.input_chain.len() <= 28 && first.forward_chain.len() <= 28);
    for other in [
        make("tch-job-b", "edition-a"),
        make("tch-job-a", "edition-b"),
    ] {
        assert_ne!(first.owner, other.owner);
    }
    for (project, network, subnet) in [
        ("other-project", "default", "10.240.0.0/28"),
        ("tch-invalid", "default", "10.240.0.1/28"),
        ("tch-invalid", "bad name", "10.240.0.0/28"),
    ] {
        assert!(network_plan(project, &subnets(&[(network, subnet)]), None).is_err());
    }
    assert!(network_plan("tch-invalid", &subnets(&[]), None).is_err());
    let foreign = "services:\n  web:\n    networks: [foreign]\n";
    let foreign = plan("tch-invalid", "10.240.0.0/28", Some((foreign, "bad")));
    refused(foreign, "Invalid owned service network");
}

#[test]
fn any_overlap_with_a_host_range_blocks_a_plan() {
    let plan = plain_plan();
    let ipv6 = plan.segments[0].ipv6.clone();
    assert_no_network_overlap(&plan, &[]).expect("free");
    for range in ["10.240.0.0/24", &ipv6, &ipv6.replace("/64", "/48")] {
        let overlap = assert_no_network_overlap(&plan, &[range.to_owned()]);
        assert!(is_network_overlap(&overlap.expect_err(range)));
    }
}

#[test]
fn isolated_compositions_use_owned_internal_bridges_and_never_restart() {
    let plan = plan("tch-job-a", "10.240.0.0/28", Some((WEB_DB, "edition-a"))).expect("plan");
    let segment = &plan.segments[0];
    let compose = yaml(&isolated_compose(WEB_DB, &plan).expect("compose"));
    for service in ["web", "db"] {
        let service = &compose["services"][service];
        assert_eq!(service["image"], "sample");
        assert_eq!(service["restart"], "no");
        assert_eq!(service["dns"], Value::Null);
        let generation = &service["labels"]["tenkacloud.isolation.generation"];
        assert_eq!(*generation, plan.generation);
    }
    let network = &compose["networks"]["default"];
    assert_eq!(network["internal"], true);
    assert_eq!(network["enable_ipv6"], true);
    let bridge = &network["driver_opts"]["com.docker.network.bridge.name"];
    assert_eq!(*bridge, segment.bridge);
    let config = network["ipam"]["config"].as_array().expect("config");
    let ranges: Vec<&Value> = config.iter().map(|entry| &entry["subnet"]).collect();
    assert_eq!(ranges, [segment.ipv4.as_str(), segment.ipv6.as_str()]);
}

fn upstream() -> InternetRequest {
    InternetRequest {
        id: "upstream".to_owned(),
        service: "web".to_owned(),
        destination: "8.8.8.8".to_owned(),
        port: 443,
        purpose: "Synthetic upstream".to_owned(),
    }
}
fn with_egress(text: &str) -> NetworkPlan {
    let compose = egress_compose_source(text, &["web".to_owned()]).expect("compose");
    let subnets = allocate_network_subnets(&compose, SMALL_POOL, &[]).expect("subnets");
    let source = PlanSource {
        compose_text: &compose,
        definition: "pinned",
        event_id: None,
        egress: &[upstream()],
    };
    network_plan("tch-egress-compose", &subnets, Some(source)).expect("plan")
}

#[test]
fn only_the_named_service_gets_a_gateway_to_the_internet() {
    let plan = with_egress(WEB_DB);
    let segment = &plan.egress_segments[0].segment;
    assert!(segment.bridge.starts_with("tce") && segment.bridge.len() == 15);
    let compose = yaml(&isolated_compose(WEB_DB, &plan).expect("compose"));
    let (web, db) = (&compose["services"]["web"], &compose["services"]["db"]);
    let network = &compose["networks"][&segment.name];
    assert_eq!(network["internal"], false);
    assert_eq!(network["labels"]["tenkacloud.isolation.owner"], plan.owner);
    assert_eq!(web["dns"], json!(["10.240.0.17"]));
    assert_eq!(web["networks"][&segment.name], json!({"gw_priority": 1}));
    assert_eq!((&db["dns"], &db["networks"]), (&Value::Null, &Value::Null));
    assert!(!plan.services["db"].contains(&segment.name));
    let dns = WEB_DB.replacen("image: sample", "image: sample\n    dns: [8.8.8.8]", 1);
    refused(
        isolated_compose(&dns, &plan),
        "services.web.dns is not in the reviewed allowlist",
    );
}

#[test]
fn the_final_composition_is_checked_on_its_own() {
    let text = "services: {web: {image: synthetic}, evil: {image: synthetic}}";
    let plan = with_egress(text);
    let output = isolated_compose(text, &plan).expect("compose");
    assert_egress_compose(&output, &plan).expect("checked");
    let network = plan.egress_segments[0].segment.name.clone();
    let mut widened = plan.clone();
    let evil = vec!["default".to_owned(), network.clone()];
    widened.services["evil"].clone_from(&evil);
    type Change<'a> = Box<dyn Fn(&mut Value) + 'a>;
    let cases: [(&NetworkPlan, &str, Change<'_>); 4] = [
        (
            &widened,
            "unauthorized Internet attachment",
            Box::new(|services| services["evil"]["networks"] = json!(evil)),
        ),
        (
            &plan,
            "DNS must be exactly",
            Box::new(|services| drop(services["web"].as_object_mut().unwrap().remove("dns"))),
        ),
        (
            &plan,
            "DNS must be exactly",
            Box::new(|services| services["web"]["dns"] = json!(["10.240.0.17", "8.8.4.4"])),
        ),
        (
            &plan,
            "differ from the guard plan",
            Box::new(|services| services["evil"]["networks"] = json!([network])),
        ),
    ];
    for (plan, message, change) in cases {
        let mut document = yaml(&output);
        change(&mut document["services"]);
        let changed = tenkacloud_yaml::stringify(&document.into());
        refused(assert_egress_compose(&changed, plan), message);
    }
}

#[test]
fn problems_cannot_prepare_their_own_internet_attachment() {
    for text in [
        "services: {app: {image: s}}\nnetworks: {egress-authored: null}",
        "services: {app: {image: s}, db: {image: s, networks: [egress-authored]}}",
        "services: {app: {image: s}, db: {image: s, networks: {egress-authored: {}}}}",
    ] {
        for services in [vec![], vec!["app".to_owned()]] {
            refused(
                egress_compose_source(text, &services),
                "reserved egress- prefix",
            );
        }
    }
    for text in [
        "services:\n  app: {image: s, networks: &n {default: {}}}\n  evil: {image: s, networks: *n}\n",
        "services:\n  app: &s {image: s}\n  evil: *s\n",
        "x-base: &b {image: s}\nservices:\n  app: {<<: *b}\n  evil: {<<: *b}\n",
    ] {
        egress_compose_source(text, &[]).expect(text);
        refused(
            egress_compose_source(text, &["app".to_owned()]),
            "YAML aliases",
        );
    }
}

#[test]
fn publications_connect_two_owned_segments_of_one_event() {
    let a = plan("tch-team-a", "10.240.0.0/28", Some((WEB_DB, "a"))).expect("plan");
    let b = plan("tch-team-b", "10.240.0.16/28", Some((WEB_DB, "b"))).expect("plan");
    let segment = b.segments[0].clone();
    let endpoint = |address: &str| PublicEndpoint {
        service: "publicweb".to_owned(),
        segment: segment.clone(),
        addresses: vec![address.to_owned(), segment.ipv6.replace("::/64", "::2")],
        port: 8080,
    };
    let share = |plan: &NetworkPlan, endpoint: PublicEndpoint| {
        let publisher = Publisher {
            plan: &b,
            endpoints: vec![endpoint],
        };
        shared_network_plan(plan, &[publisher], &[&a, &b])
    };
    let from = share(&a, endpoint("10.240.0.18")).expect("shared");
    let to = share(&b, endpoint("10.240.0.18")).expect("shared");
    assert_eq!(from.public_routes.len(), 2);
    assert_eq!(to.public_routes, from.public_routes);
    let route = &from.public_routes[0];
    assert_eq!((&route.from_project, route.port), (&a.project, 8080));
    assert_eq!(route.publisher_project, b.project);
    let retained = json!(from.public_routes);
    for (plan, shared) in [(&a, &from), (&b, &to)] {
        let read = retained_public_plan(plan, Some(&retained)).expect("retained");
        assert_eq!(read, *shared);
    }
    let elsewhere = NetworkPlan {
        event_id: "other-event".to_owned(),
        ..a.clone()
    };
    let elsewhere = share(&elsewhere, endpoint("10.240.0.18")).expect("shared");
    assert!(elsewhere.public_routes.is_empty());
    refused(share(&a, endpoint("127.0.0.1")), "owned segment");
    let mut forged = endpoint("10.240.0.18");
    forged.segment.bridge = "unowned".to_owned();
    refused(share(&a, forged), "Invalid owned DMZ endpoint");
}

#[test]
fn deadlines_grow_with_the_admitted_routes_up_to_a_bound() {
    let base = plain_plan();
    let segment = &base.segments[0];
    let route = PublicRoute {
        from: segment.clone(),
        to: segment.clone(),
        address: "10.240.0.2".to_owned(),
        port: 8080,
        service: "web".to_owned(),
        publisher_project: base.project.clone(),
        publisher_owner: base.owner.clone(),
        from_project: base.project.clone(),
        from_owner: base.owner.clone(),
    };
    let with = |count: usize| NetworkPlan {
        public_routes: vec![route.clone(); count],
        ..base.clone()
    };
    let millis = Duration::from_millis;
    for (plan, previous, expected) in [(10, 0, 23_000), (0, 256, 45_600), (256, 256, 120_000)] {
        assert_eq!(
            publish_deadline(&with(plan), &with(previous)),
            millis(expected)
        );
    }
    for (runtimes, routes, expected) in [
        (0, 0, 20_000),
        (4, 0, 40_000),
        (2, 10, 32_000),
        (40, 0, 120_000),
    ] {
        let plan = with(routes);
        assert_eq!(runtimes_deadline(&vec![&plan; runtimes]), millis(expected));
    }
}

/// A guard whose `docker` and restore commands are logged, and held until the test releases them.
struct Ordered {
    guard: Arc<NetworkGuard>,
    plan: NetworkPlan,
    log: Arc<Mutex<Vec<&'static str>>>,
    hold: std::sync::mpsc::Sender<()>,
}

/// Holds the first `ip6tables-restore`, the last change of an installation.
fn ordered() -> (Ordered, oneshot::Receiver<()>) {
    let plan = plain_plan();
    let machine = Machine::new(plan.clone());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let (reached, waiting) = oneshot::channel();
    let (events, mut first) = (log.clone(), Some((held, reached)));
    machine.answer(move |call| {
        let input = call.input.as_deref()?;
        let quarantine = input.contains("tc-quarantine-v1:");
        let event = if quarantine { "quarantine" } else { "install" };
        events.lock().expect("log").push(event);
        if call.program == "ip6tables-restore"
            && let Some((held, reached)) = first.take()
        {
            reached.send(()).expect("test");
            held.recv().expect("release");
        }
        None
    });
    let ordered = Ordered {
        guard: Arc::new(machine.guard()),
        plan,
        log,
        hold,
    };
    (ordered, waiting)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quarantine_never_shifts_the_positions_of_an_installation() {
    let (ordered, reached) = ordered();
    let spawn = |quarantine: bool| {
        let (guard, plan) = (ordered.guard.clone(), ordered.plan.clone());
        tokio::spawn(async move {
            if quarantine {
                return guard.quarantine(&plan).await;
            }
            guard.install(&plan).await
        })
    };
    let installing = spawn(false);
    reached.await.expect("installation");
    let quarantine = spawn(true);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(*ordered.log.lock().expect("log"), ["install", "install"]);
    ordered.hold.send(()).expect("held");
    installing.await.expect("task").expect("install");
    quarantine.await.expect("task").expect("quarantine");
    let log = ordered.log.lock().expect("log");
    assert_eq!(*log, ["install", "install", "quarantine", "quarantine"]);
}

#[tokio::test]
async fn an_abandoned_installation_still_finishes() {
    let plan = plain_plan();
    let machine = Machine::new(plan.clone());
    let guard = machine.guard();
    {
        let mut install = Box::pin(guard.install(&plan));
        let first = futures_util::poll!(&mut install);
        assert!(first.is_pending());
    }
    guard.quarantine(&plan).await.expect("quarantine");
    let closed = |ipv6| machine.has_chain(ipv6, &plan.input_chain);
    assert!(closed(false) && closed(true));
}

/// A guarded container behind a loopback transport, as Docker and `ip` describe it.
fn relay() -> (Machine, RelayRequest) {
    let machine = Machine::new(plain_plan());
    let (container, network) = ("a".repeat(64), "b".repeat(64));
    machine.answer(move |call| {
        let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
        let labels = json!({
            "com.docker.compose.project": "tch-relay",
            "com.docker.compose.service": "web",
        });
        let answer = match args.as_slice() {
            ["info", ..] => json!({
                "OSType": "linux", "OperatingSystem": "Linux", "ServerVersion": "28.4.0",
                "SecurityOptions": ["name=seccomp"], "ID": "daemon",
            }),
            ["ps", ..] => return Some(Ok(container.clone())),
            ["inspect", ..] => json!([{
                "Id": container, "State": {"Running": true}, "Config": {"Labels": labels},
                "HostConfig": {"Privileged": false, "NetworkMode": "x", "CapAdd": null},
                "NetworkSettings": {"Networks": {"tch-relay_default": {
                    "NetworkID": network, "IPAddress": "10.240.0.2",
                }}},
            }]),
            ["network", "inspect", ..] => json!([{
                "Name": "tch-relay_default", "Id": network, "Internal": true, "Driver": "bridge",
                "Labels": labels, "Options": {},
                "IPAM": {"Config": [{"Subnet": "10.240.0.0/28", "Gateway": "10.240.0.1"}]},
            }]),
            ["-j", "route", "get", _] => json!([{"dev": format!("br-{}", &network[..12])}]),
            _ => return None,
        };
        Some(Ok(answer.to_string()))
    });
    let request = RelayRequest {
        project: "tch-relay".to_owned(),
        binding: RelayBinding {
            service: "web".to_owned(),
            host_port: 30_000,
            port: 8080,
            networks: vec!["default".to_owned()],
        },
        plan: None,
    };
    (machine, request)
}

#[tokio::test]
async fn a_transport_reaches_only_the_container_it_was_opened_for() {
    let (machine, request) = relay();
    let guard = machine.guard();
    let target = guard.relay_target(&request, None).await.expect("target");
    assert_eq!((target.host.as_str(), target.port), ("10.240.0.2", 8080));
    assert!(target.identity.contains(&"a".repeat(64)));
    let again = guard.relay_target(&request, Some(&target)).await;
    assert_eq!(again, Ok(target.clone()));
    let stale = RelayTarget {
        identity: "restarted".to_owned(),
        ..target
    };
    refused(
        guard.relay_target(&request, Some(&stale)).await,
        "generation changed",
    );
    let mut other = request.clone();
    other.binding.networks.push("extra".to_owned());
    refused(
        guard.relay_target(&other, None).await,
        "attachments changed",
    );
    let mut invalid = request.clone();
    invalid.binding.service = "web;id".to_owned();
    refused(guard.relay_target(&invalid, None).await, "Invalid internal");
    machine.state().socket_trusted = false;
    refused(guard.relay_target(&request, None).await, "Unverified local");
}
