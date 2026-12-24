use super::*;

const EGRESS: Extra = Extra {
    publications: 0,
    egress: true,
};

fn routes(f: &Fixture, project: &str) -> usize {
    f.machine.rules.borrow()[project].egress_routes.len()
}

async fn revoke(f: &Fixture) -> Result<()> {
    let ledger = Rc::clone(&f.ledger);
    let persist = move || ledger.revoke();
    f.engine
        .update_internet_access("event", "sample", &persist, true)
        .await
}

#[test]
fn an_approval_opens_only_what_was_requested_and_a_revocation_closes_it_at_once() {
    run(async {
        let f = Fixture::new();
        let job = f.pending("alpha", EGRESS);
        f.start(&job).await.0.unwrap();
        assert_eq!(routes(&f, "tch-alpha"), 1);
        revoke(&f).await.unwrap();
        assert_eq!(routes(&f, "tch-alpha"), 0);
        assert!(f.admitted(&job));
        // The network of the revoked request stays the environment's own until it is removed.
        let unit = ComposeUnit::of(&f.ledger.job("alpha")).unwrap().unwrap();
        assert_eq!(unit.egress_request_ids.unwrap(), ["upstream"]);
        let again = f.pending("beta", EGRESS);
        f.ledger.revoke().unwrap();
        f.start(&again).await.0.unwrap();
        assert!(
            f.machine.rules.borrow()["tch-beta"]
                .egress_segments
                .is_empty()
        );
    });
}

#[test]
fn a_decision_that_cannot_be_applied_halts_the_environments_it_affects() {
    run(async {
        for (revoking, stops) in [(true, true), (true, false), (false, true)] {
            let f = Fixture::new();
            let job = f.running("alpha", EGRESS).await;
            f.machine.fail("publish", "Synthetic failure.");
            if !stops {
                f.machine.fail("stop-owned", "Synthetic shutdown failure.");
            }
            let updated = if revoking {
                revoke(&f).await
            } else {
                f.engine
                    .update_internet_access("event", "sample", &|| Ok(()), false)
                    .await
            };
            let refused = updated.unwrap_err().to_string();
            let decision = if revoking { "revoked" } else { "saved" };
            assert!(refused.starts_with(&format!("Internet access approval was {decision}. ")));
            assert!(refused.ends_with(" Synthetic failure."), "{refused}");
            assert_eq!(refused.contains("could not be halted"), !stops);
            assert_eq!(f.ledger.grants.borrow().is_empty(), revoking);
            assert!(!f.admitted(&job));
        }
    });
}

#[test]
fn an_approval_that_is_not_saved_changes_nothing() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", EGRESS).await;
        let refuse = || fail!("Synthetic disk full");
        let refused = f
            .engine
            .update_internet_access("event", "sample", &refuse, false)
            .await;
        assert_eq!(refused.unwrap_err().to_string(), "Synthetic disk full");
        assert!(f.admitted(&job));
        assert_eq!(
            f.machine.count("publish") + f.machine.count("quarantine"),
            0
        );
    });
}

#[test]
fn a_start_that_a_revocation_overtook_is_rolled_back() {
    run(async {
        for action in ["install", "ready"] {
            let f = Fixture::new();
            let gate = f.machine.hold(action);
            let job = f.pending("alpha", EGRESS);
            let change = async {
                f.machine.until(action).await;
                let release = async {
                    settle().await;
                    assert!(f.ledger.grants.borrow().is_empty());
                    gate.add_permits(9);
                };
                futures_util::future::join(revoke(&f), release)
                    .await
                    .0
                    .unwrap();
            };
            let ((started, retained), ()) = futures_util::future::join(f.start(&job), change).await;
            assert_eq!(
                started.unwrap_err().to_string(),
                "Competition network policy is changing"
            );
            assert_eq!(retained.last(), Some(&None));
            assert!(!f.engine.network_supported(&job).unwrap());
        }
    });
}

#[test]
fn a_stopped_environment_is_reset_without_being_started() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", EGRESS).await;
        f.engine.pause(&job).await.unwrap();
        let mut stopped = f.ledger.job("alpha");
        stopped.status = JobStatus::Stopped;
        f.ledger.put(stopped);
        f.machine.forget();
        revoke(&f).await.unwrap();
        assert_eq!(f.machine.actions(), ["reset"]);
    });
}

#[test]
fn a_declared_request_needs_the_guard_even_to_run_without_it() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", EGRESS);
        let refused = f.start(&job).await.0.unwrap_err().to_string();
        assert!(refused.contains("a request, not approval"), "{refused}");
        assert!(f.engine.check_internet_access(&[]).is_err());
        let availability = f.engine.internet_access_availability().unwrap();
        assert_eq!(availability["available"], false);
        let availability = Fixture::new()
            .engine
            .internet_access_availability()
            .unwrap();
        assert_eq!(availability, json!({ "available": true }));
    });
}
