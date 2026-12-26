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

/// Changes the access of every team while one of them, on its way up, waits for `gate`.
async fn change_during(f: &Fixture, gate: &Semaphore, revoking: bool) -> Result<()> {
    f.machine.until("ready").await;
    let release = async {
        settle().await;
        gate.add_permits(9);
    };
    let change = async {
        if revoking {
            return revoke(f).await;
        }
        f.engine
            .update_internet_access("event", "sample", &|| Ok(()), false)
            .await
    };
    futures_util::future::join(change, release).await.0
}

#[test]
fn a_change_during_one_failing_start_spares_the_other_teams() {
    run(async {
        for revoking in [true, false] {
            let f = Fixture::new();
            let other = f.running("alpha", EGRESS).await;
            let job = f.pending("beta", EGRESS);
            let gate = Rc::new(Semaphore::new(0));
            let held = Rc::clone(&gate);
            f.machine.on("ready", move |_| {
                let held = Rc::clone(&held);
                async move {
                    held.acquire().await.unwrap().forget();
                    // A revocation makes the start fail by itself.
                    if !revoking {
                        fail!("Synthetic failure.");
                    }
                    Ok(())
                }
            });
            f.machine.on("compose-down", |_| async {
                settle().await;
                Ok(())
            });
            let change = change_during(&f, &gate, revoking);
            let ((started, _), changed) = futures_util::future::join(f.start(&job), change).await;
            assert!(started.is_err());
            changed.unwrap();
            assert!(f.admitted(&other) && f.machine.up.borrow().len() == 1);
        }
    });
}

#[test]
fn a_change_during_one_resumption_spares_the_other_teams() {
    run(async {
        let f = Fixture::new();
        let other = f.running("alpha", EGRESS).await;
        let job = f.running("beta", EGRESS).await;
        f.engine.pause(&job).await.unwrap();
        let gate = f.machine.hold("ready");
        let resumed = f.engine.resume(&job);
        let change = change_during(&f, &gate, true);
        let (resumed, changed) = futures_util::future::join(resumed, change).await;
        // Its rules were those from before the change.
        assert!(resumed.is_err());
        changed.unwrap();
        assert!(f.admitted(&other) && f.machine.up.borrow().len() == 1);
        // It starts once the change is over, with what is allowed now.
        f.machine.succeed("ready");
        f.engine.resume(&f.ledger.job("beta")).await.unwrap();
        assert!(f.admitted(&job) && routes(&f, "tch-beta") == 0);
    });
}

#[test]
fn a_resumption_waits_for_a_change_that_is_being_applied() {
    run(async {
        let f = Fixture::new();
        let other = f.running("alpha", EGRESS).await;
        let job = f.running("beta", EGRESS).await;
        f.engine.pause(&job).await.unwrap();
        let gate = f.machine.hold("publish");
        let resumed = async {
            f.machine.until("publish").await;
            let release = async {
                settle().await;
                gate.add_permits(9);
            };
            let resumed = f.engine.resume(&job);
            futures_util::future::join(resumed, release).await.0
        };
        let (changed, resumed) = futures_util::future::join(revoke(&f), resumed).await;
        changed.unwrap();
        resumed.unwrap();
        assert!(f.admitted(&other) && f.admitted(&job));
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
