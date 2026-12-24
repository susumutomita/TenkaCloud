use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::json;
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Fault, Result};
use tokio::sync::oneshot;
use tokio::task::{LocalSet, spawn_local, yield_now};

use super::fixture::{ingress, machine, registration, single, tunnel};
use super::*;
use crate::command::Command;
use crate::machine::{Machine, mutates};
use crate::rules::is_closure;

fn plan() -> VpnPlan {
    vpn_plan(&single()).expect("registration")
}
fn refused<T: std::fmt::Debug>(result: Result<T>, message: &str) {
    let error = result.expect_err(message).to_string();
    assert!(error.contains(message), "{error}");
}
fn seal_rule(plan: &VpnPlan, parent: &str, direction: &str) -> String {
    let generation = &plan.generation;
    format!(
        "-A {parent} {direction} tcwg0 -m comment --comment tc-vpn-seal-v1:{generation} -j DROP"
    )
}
fn sealed(machine: &Machine, plan: &VpnPlan) -> bool {
    let seals = [("INPUT", "-i"), ("FORWARD", "-i"), ("FORWARD", "-o")];
    [false, true].iter().all(|ipv6| {
        seals.iter().all(|(parent, direction)| {
            let rules = machine.chain(*ipv6, parent);
            rules.contains(&seal_rule(plan, parent, direction))
        })
    })
}
fn fail_when(
    machine: &Machine,
    plan: &VpnPlan,
    mut fails: impl FnMut(&Command) -> bool + Send + 'static,
) {
    let plan = plan.clone();
    machine.answer(move |call| {
        if fails(call) {
            return Some(Err("injected".to_owned()));
        }
        tunnel(&plan, call)
    });
}

#[tokio::test]
async fn sealing_is_idempotent_and_admits_nobody() {
    let plan = plan();
    let machine = machine(&plan);
    let ingress = ingress(&machine, &plan);
    assert!(machine.state().calls.is_empty());
    ingress.seal().expect("seal");
    let mutations = machine.mutations();
    ingress.seal().expect("seal");
    assert_eq!(machine.mutations(), mutations);
    assert!(sealed(&machine, &plan));
    assert!(ingress.authorize("10.251.0.2", "event", "alpha").is_err());
    machine.state().root = false;
    refused(ingress.seal(), "native Linux root controller");
}

#[tokio::test]
async fn an_empty_snapshot_admits_registered_peers_to_the_portal_only() {
    let plan = plan();
    let machine = machine(&plan);
    let ingress = ingress(&machine, &plan);
    ingress.reconcile(Vec::new()).await.expect("reconcile");
    assert!(!sealed(&machine, &plan));
    assert_eq!(ingress.authorize("10.251.0.2", "event", "alpha"), Ok(()));
    assert!(ingress.authorize("10.251.0.2", "event", "beta").is_err());
    let state = machine.state();
    let adds: Vec<&Command> = state
        .calls
        .iter()
        .filter(|call| call.program == "ipset" && call.args[0] == "add")
        .collect();
    assert_eq!(adds.len(), 2);
    for add in adds {
        assert_eq!(add.args[add.args.len() - 3..], ["timeout", "55", "-exist"]);
    }
    let bodies: Vec<&String> = state
        .calls
        .iter()
        .filter_map(|call| call.input.as_ref())
        .collect();
    let portal = |body: &&&String| body.contains("--dport 5175") && body.contains("--match-set");
    assert_eq!(bodies.iter().filter(portal).count(), 2);
    assert!(
        !bodies
            .iter()
            .any(|body| body.contains("_F ") && body.contains("ACCEPT"))
    );
}

#[tokio::test]
async fn an_audit_keeps_identities_and_a_failure_withdraws_them() {
    let plan = plan();
    let machine = machine(&plan);
    let ingress = ingress(&machine, &plan);
    ingress.reconcile(Vec::new()).await.expect("reconcile");
    ingress.seal().expect("seal");
    assert!(sealed(&machine, &plan));
    assert_eq!(ingress.authorize("10.251.0.2", "event", "alpha"), Ok(()));
    fail_when(&machine, &plan, |call| call.program == "ip6tables-restore");
    refused(ingress.reconcile(Vec::new()).await, "ip6tables-restore");
    assert!(sealed(&machine, &plan));
    assert!(ingress.authorize("10.251.0.2", "event", "alpha").is_err());
}

#[tokio::test]
async fn a_restarted_controller_adopts_only_its_own_empty_sets() {
    let plan = plan();
    let machine = machine(&plan);
    ingress(&machine, &plan)
        .reconcile(Vec::new())
        .await
        .expect("reconcile");
    let restarted = ingress(&machine, &plan);
    restarted.seal().expect("seal");
    assert!(sealed(&machine, &plan));
    restarted.reconcile(Vec::new()).await.expect("reconcile");
    let state = machine.state();
    let flushes = state.calls.iter();
    let flushes = flushes.filter(|call| call.program == "ipset" && call.args[0] == "flush");
    assert_eq!(flushes.count(), 2);
}

#[tokio::test]
async fn a_forged_closure_never_stays_ahead_of_the_seal() {
    let plan = plan();
    for marker in ["tc-quarantine-v1:", "tc-vpn-seal-v1:"] {
        let machine = machine(&plan);
        let ingress = ingress(&machine, &plan);
        ingress.seal().expect("seal");
        let forged = format!(
            "-A INPUT -m comment --comment {marker}{} -j ACCEPT",
            "a".repeat(64)
        );
        machine.edit(false, "INPUT", |rules| rules.insert(0, forged.clone()));
        let before = machine.mutations();
        let guard = machine.guard();
        let session = guard.direct_session();
        let prepared = Backend::new(&session, &plan).prepare(&[]).await;
        refused(prepared, "leading dual-stack seal");
        assert_eq!(machine.mutations(), before);
        ingress.seal().expect("seal");
        assert_eq!(
            machine.chain(false, "INPUT")[0],
            seal_rule(&plan, "INPUT", "-i")
        );
    }
}

#[tokio::test]
async fn identities_that_the_host_reaches_elsewhere_change_nothing() {
    let mut lan = single();
    lan["peers"][0]["ipv4"] = json!("192.168.1.50");
    let lan = vpn_plan(&lan).expect("registration");
    let route = |route: serde_json::Value| Some(route);
    for (plan, route, message) in [
        (
            lan,
            None,
            "VPN identity 192.168.1.50 overlaps host network 192.168.1.10/24 on eth0",
        ),
        (
            plan(),
            route(json!({"dst": "10.251.0.2", "gateway": "192.168.1.1", "dev": "eth0"})),
            "VPN identity 10.251.0.2 overlaps host network 10.251.0.2 on eth0",
        ),
        (
            plan(),
            route(json!({"dst": "fd55::/64", "gateway": "fe80::1", "dev": "eth0"})),
            "VPN identity fd55::1 overlaps host network fd55::/64 on eth0",
        ),
        (
            plan(),
            route(json!({"type": "blackhole", "dst": "10.251.0.0/24"})),
            "VPN identity 10.251.0.1 overlaps host network 10.251.0.0/24 on no device",
        ),
    ] {
        let machine = machine(&plan);
        machine.state().routes.extend(route);
        let ingress = ingress(&machine, &plan);
        ingress.seal().expect("seal");
        let before = machine.mutations();
        refused(ingress.reconcile(Vec::new()).await, message);
        assert_eq!(machine.mutations(), before);
        assert!(sealed(&machine, &plan));
    }
}

/// Every rule that admits traffic ahead of the interface's own seal.
fn admitted_ahead_of_seal(machine: &Machine, plan: &VpnPlan) -> Vec<String> {
    let mut violations = Vec::new();
    for ipv6 in [false, true] {
        for (parent, directions) in [("INPUT", &["-i"][..]), ("FORWARD", &["-i", "-o"])] {
            let rules = machine.chain(ipv6, parent);
            let seal = directions.iter().map(|direction| {
                let seal = seal_rule(plan, parent, direction);
                rules.iter().position(|rule| *rule == seal)
            });
            match seal.collect::<Option<Vec<_>>>() {
                Some(seals) => {
                    let last = seals.into_iter().max().unwrap_or_default();
                    let ahead = rules[..last].iter();
                    violations.extend(ahead.filter(|rule| !is_closure(rule)).cloned());
                }
                None => violations.push(format!("{parent} lost its seal")),
            }
        }
    }
    violations
}

#[tokio::test]
async fn only_drops_precede_the_seal_whichever_step_of_a_preparation_fails() {
    let plan = plan();
    for committed in [false, true] {
        let setup = async || {
            let machine = machine(&plan);
            let ingress = ingress(&machine, &plan);
            if committed {
                ingress.reconcile(Vec::new()).await.expect("reconcile");
            }
            ingress.seal().expect("seal");
            machine
        };
        let prepare = async |machine: &Machine| {
            let guard = machine.guard();
            let session = guard.direct_session();
            Backend::new(&session, &plan).prepare(&[]).await
        };
        let probe = setup().await;
        let before = probe.mutations();
        prepare(&probe).await.expect("prepare");
        let steps = probe.mutations() - before;
        assert!(steps > 10, "{steps}");
        for step in 0..=steps {
            let machine = setup().await;
            let mut seen = 0;
            fail_when(&machine, &plan, move |call| {
                seen += usize::from(mutates(call));
                mutates(call) && seen == step + 1
            });
            assert_eq!(prepare(&machine).await.is_ok(), step == steps, "{step}");
            let violations = admitted_ahead_of_seal(&machine, &plan);
            assert_eq!(violations, Vec::<String>::new(), "step {step}");
        }
    }
}

#[tokio::test]
async fn repeated_preparations_keep_one_spoof_drop_per_peer() {
    let plan = plan();
    let machine = machine(&plan);
    let ingress = ingress(&machine, &plan);
    for _ in 0..3 {
        ingress.reconcile(Vec::new()).await.expect("reconcile");
    }
    for ipv6 in [false, true] {
        for parent in ["INPUT", "FORWARD"] {
            let rules = machine.chain(ipv6, parent);
            let spoof = |rule: &&String| rule.contains(" -s ") && rule.contains("tc-vpn-seal-v1:");
            assert_eq!(rules.iter().filter(spoof).count(), 1);
        }
    }
}

#[tokio::test]
async fn a_transient_failure_recovers_on_the_next_reconciliation() {
    let plan = plan();
    for body in ["", "--dport 5175"] {
        let machine = machine(&plan);
        let ingress = ingress(&machine, &plan);
        fail_when(&machine, &plan, move |call| {
            let input = call.input.as_deref().unwrap_or_default();
            call.program == "ip6tables-restore" && input.contains(body)
        });
        assert!(ingress.reconcile(Vec::new()).await.is_err());
        assert!(sealed(&machine, &plan));
        fail_when(&machine, &plan, |_| false);
        ingress.reconcile(Vec::new()).await.expect("reconcile");
        assert!(!sealed(&machine, &plan));
        assert_eq!(ingress.authorize("10.251.0.2", "event", "alpha"), Ok(()));
    }
}

const OTHER_INTERFACE: &str = "-A INPUT -i tcwg1 -m comment --comment tc-vpn-seal-v1:";

/// A host whose previous registration left its seals, and one of another interface.
async fn rotated() -> (Machine, VpnPlan, VpnPlan, String) {
    let first = plan();
    let machine = machine(&first);
    let ingress = ingress(&machine, &first);
    ingress.reconcile(Vec::new()).await.expect("reconcile");
    ingress.seal().expect("seal");
    let other = format!("{OTHER_INTERFACE}{} -j DROP", first.generation);
    machine.edit(false, "INPUT", |rules| rules.insert(0, other.clone()));
    let mut next = single();
    next["participantPort"] = json!(5176);
    (
        machine,
        first,
        vpn_plan(&next).expect("registration"),
        other,
    )
}

#[tokio::test]
async fn a_new_registration_retires_the_seals_of_the_previous_one() {
    let (machine, _, next, other) = rotated().await;
    ingress(&machine, &next)
        .reconcile(Vec::new())
        .await
        .expect("reconcile");
    let spoof = |parent: &str, address: &str| {
        let generation = &next.generation;
        format!(
            "-A {parent} -s {address} ! -i tcwg0 -m comment --comment tc-vpn-seal-v1:{generation} -j DROP"
        )
    };
    let seals = |ipv6, parent: &str| {
        let mut rules = machine.chain(ipv6, parent);
        rules.retain(|rule| rule.contains("tc-vpn-seal-v1:"));
        rules
    };
    assert_eq!(seals(false, "INPUT"), [spoof("INPUT", "10.251.0.2"), other]);
    assert_eq!(seals(false, "FORWARD"), [spoof("FORWARD", "10.251.0.2")]);
    assert_eq!(seals(true, "INPUT"), [spoof("INPUT", "fd55::2")]);
    assert_eq!(seals(true, "FORWARD"), [spoof("FORWARD", "fd55::2")]);
}

#[tokio::test]
async fn a_seal_that_cannot_be_retired_closes_the_new_registration() {
    let (machine, first, next, _) = rotated().await;
    let stale = format!("tc-vpn-seal-v1:{}", first.generation);
    fail_when(&machine, &next, move |call| {
        call.args.contains(&"-D".to_owned()) && call.args.contains(&stale)
    });
    let ingress = ingress(&machine, &next);
    assert!(ingress.reconcile(Vec::new()).await.is_err());
    assert!(sealed(&machine, &next));
    assert!(ingress.authorize("10.251.0.2", "event", "alpha").is_err());
}

/// Scheduling only: preparations end when a test says so.
#[derive(Default)]
struct Scheduled {
    waiting: RefCell<VecDeque<oneshot::Sender<()>>>,
    prepared: Cell<usize>,
    commits: Cell<usize>,
    open: Cell<bool>,
    fail_commit: Cell<bool>,
}

impl Scheduled {
    async fn release(&self) {
        while self.waiting.borrow().is_empty() {
            yield_now().await;
        }
        let waiting = self.waiting.borrow_mut().pop_front();
        waiting.expect("preparation").send(()).expect("listening");
    }
}

#[async_trait(?Send)]
impl VpnBackend for Rc<Scheduled> {
    fn seal(&self) -> Result<()> {
        self.open.set(false);
        Ok(())
    }
    async fn prepare(&self, _: Vec<VpnAdmission>) -> Result<VpnProof> {
        let (sender, receiver) = oneshot::channel();
        self.waiting.borrow_mut().push_back(sender);
        self.prepared.set(self.prepared.get() + 1);
        receiver.await.map_err(|_| Fault::internal("abandoned"))?;
        Ok(VpnProof {
            generation: plan().generation,
            verified_at: 1000,
        })
    }
    fn commit(&self, _: &VpnProof) -> Result<()> {
        if self.fail_commit.get() {
            fail!("partial commit");
        }
        self.commits.set(self.commits.get() + 1);
        self.open.set(true);
        Ok(())
    }
    fn validate(&self, _: &[VpnAdmission], _: i64) -> Result<()> {
        Ok(())
    }
    fn now(&self) -> i64 {
        1000
    }
}

fn scheduled() -> (Rc<Scheduled>, VpnIngress) {
    let backend = Rc::new(Scheduled::default());
    let ingress = VpnIngress::new(plan(), Box::new(backend.clone()));
    (backend, ingress)
}
fn reconciling(ingress: &VpnIngress) -> tokio::task::JoinHandle<Result<()>> {
    let ingress = ingress.clone();
    spawn_local(async move { ingress.reconcile(Vec::new()).await })
}

#[tokio::test]
async fn a_seal_during_preparation_wins() {
    let work = async {
        let (backend, ingress) = scheduled();
        let task = reconciling(&ingress);
        while backend.prepared.get() == 0 {
            yield_now().await;
        }
        ingress.seal().expect("seal");
        backend.release().await;
        let error = task.await.expect("task").expect_err("revoked");
        assert!(is_vpn_policy_revoked(&error));
        assert_eq!((backend.commits.get(), backend.open.get()), (0, false));
    };
    LocalSet::new().run_until(work).await;
}

#[tokio::test]
async fn later_snapshots_replace_earlier_ones_for_every_caller() {
    let work = async {
        let (backend, ingress) = scheduled();
        let tasks = [(); 3].map(|()| reconciling(&ingress));
        for _ in 0..4 {
            yield_now().await;
        }
        assert!(!backend.open.get());
        backend.release().await;
        backend.release().await;
        for task in tasks {
            task.await.expect("task").expect("latest policy");
        }
        assert_eq!((backend.prepared.get(), backend.commits.get()), (2, 1));
        assert!(backend.open.get());
    };
    LocalSet::new().run_until(work).await;
}

#[tokio::test]
async fn a_failed_commit_withdraws_every_identity() {
    let work = async {
        let (backend, ingress) = scheduled();
        let first = reconciling(&ingress);
        backend.release().await;
        first.await.expect("task").expect("policy");
        assert_eq!(ingress.authorize("10.251.0.2", "event", "alpha"), Ok(()));
        backend.fail_commit.set(true);
        let second = reconciling(&ingress);
        backend.release().await;
        refused(second.await.expect("task"), "partial commit");
        assert!(!backend.open.get());
        assert!(ingress.authorize("10.251.0.2", "event", "alpha").is_err());
    };
    LocalSet::new().run_until(work).await;
}

#[test]
fn every_peer_of_a_registration_is_known() {
    assert_eq!(vpn_plan(&registration()).expect("plan").peers.len(), 3);
}
