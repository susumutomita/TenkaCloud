use super::*;

async fn operate(f: &Fixture, operation: &str, job: &Job) -> Result<()> {
    match operation {
        "pause" => f.engine.pause(job).await,
        "recover" => f.engine.recover(job).await,
        "resume" => f.engine.resume(job).await,
        _ => f.engine.stop(job).await,
    }
}

#[test]
fn an_environment_whose_file_changed_is_stopped_instead_of_operated() {
    run(async {
        for operation in ["pause", "recover", "resume", "stop"] {
            for missing in [false, true] {
                let f = Fixture::new();
                let job = f.running("alpha", Extra::default()).await;
                match missing {
                    true => fs::remove_file(f.compose_path(&job)).unwrap(),
                    false => fs::write(f.compose_path(&job), "untrusted").unwrap(),
                }
                f.machine.forget();
                let operated = operate(&f, operation, &job).await;
                if (operation, missing) == ("stop", true) {
                    // Removal writes the private plan again, and needs nothing else.
                    operated.unwrap();
                    assert_eq!(f.machine.count("compose-down"), 1);
                    continue;
                }
                assert!(operated.is_err());
                assert!(f.machine.position("quarantine") < f.machine.position("stop-owned"));
                assert_eq!(
                    f.machine.count("compose-down") + f.machine.count("compose-stop"),
                    0
                );
                assert!(!f.admitted(&job));
                assert_eq!(f.status(&job), JobStatus::Stopped);
            }
        }
    });
}

#[test]
fn requests_are_answered_while_audits_and_shutdowns_are_slow() {
    run(async {
        let f = Fixture::new();
        let mut jobs = Vec::new();
        for index in 0..6 {
            jobs.push(f.running(&format!("job-{index}"), Extra::default()).await);
        }
        let audit = Rc::new(Semaphore::new(0));
        let held = Rc::clone(&audit);
        f.machine.on("audit", move |project| {
            let held = Rc::clone(&held);
            async move {
                if project == "tch-job-0" {
                    held.acquire().await.unwrap().forget();
                    fail!("Delayed daemon audit failed");
                }
                Ok(())
            }
        });
        let quarantine = f.machine.hold("quarantine");
        f.machine.fail("stop-owned", "Shutdown unconfirmed");
        f.machine.now.set(11_001);
        for _ in 0..20 {
            assert!(jobs.iter().all(|job| f.admitted(job)));
            settle().await;
        }
        audit.add_permits(1);
        eventually(|| f.status(&jobs[0]) == JobStatus::Failed).await;
        assert!(!f.admitted(&jobs[0]));
        assert!(jobs[1..].iter().all(|job| f.admitted(job)));
        quarantine.add_permits(1);
        f.engine.drain_network_checks().await.unwrap();
        let halted = f.ledger.job("job-0");
        assert_eq!(halted.status, JobStatus::Failed);
        assert!(halted.error.unwrap().contains("could not be confirmed"));
    });
}

#[test]
fn an_expired_proof_ends_the_admission_at_once() {
    run(async {
        for publishing in [false, true] {
            let f = Fixture::new();
            let job = f.running("alpha", Extra::default()).await;
            let gates = ["audit", "quarantine"].map(|action| f.machine.hold(action));
            let publish = f.machine.hold("publish");
            let engine = Rc::clone(f.engine());
            let publication = async {
                if publishing {
                    f.machine.succeed("audit");
                    let _ = engine.reconcile_publications("event", None, None).await;
                }
            };
            let expiry = async {
                if publishing {
                    f.machine.until("publish").await;
                    assert!(
                        f.engine
                            .surface(&job)
                            .unwrap_err()
                            .to_string()
                            .contains("is changing")
                    );
                }
                f.machine.now.set(61_002);
                assert!(!f.admitted(&job));
                assert_eq!(f.status(&job), JobStatus::Failed);
                // The sweep that finds it does not wait for the shutdown either.
                f.engine.audit_networks().await.unwrap();
                publish.add_permits(1);
                gates.iter().for_each(|gate| gate.add_permits(9));
            };
            futures_util::future::join(publication, expiry).await;
            f.engine.drain_network_checks().await.unwrap();
            assert_eq!(f.status(&job), JobStatus::Stopped);
            assert!(!f.admitted(&job));
        }
    });
}

#[test]
fn a_later_operation_waits_for_the_halt_and_sees_its_result() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        f.machine.fail("audit", "Audit drift");
        let quarantine = f.machine.hold("quarantine");
        f.machine.now.set(11_001);
        f.admitted(&job);
        f.machine.until("quarantine").await;
        f.machine.forget();
        let resume = f.engine.resume(&job);
        let release = async {
            settle().await;
            assert!(f.machine.actions().is_empty());
            quarantine.add_permits(9);
        };
        let (resumed, ()) = futures_util::future::join(resume, release).await;
        assert!(resumed.is_err());
        assert_eq!(f.machine.actions()[..3], ["stop-owned", "reset", "retain"]);
        assert!(!f.admitted(&job));
    });
}

#[test]
fn an_unconfirmed_shutdown_is_retried_until_it_succeeds() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        f.machine.fail("quarantine", "Transient xtables failure");
        f.machine.fail("stop-owned", "Transient Docker failure");
        fs::write(f.compose_path(&job), "untrusted").unwrap();
        assert!(f.engine.pause(&job).await.is_err());
        // The organizer finds every cause in the terminal, and only a summary elsewhere.
        assert!(
            f.machine
                .log
                .borrow()
                .last()
                .unwrap()
                .contains("Transient Docker failure")
        );
        assert_eq!(f.status(&job), JobStatus::Failed);
        let refused = f.engine.resume(&job).await.unwrap_err().to_string();
        assert!(refused.contains("shutdown is unconfirmed"), "{refused}");
        f.machine.succeed("quarantine");
        f.machine.succeed("stop-owned");
        f.machine.forget();
        f.engine.audit_networks().await.unwrap();
        f.engine.drain_network_checks().await.unwrap();
        assert_eq!(
            f.machine.actions(),
            ["quarantine", "retain", "stop-owned", "reset", "retain"]
        );
        assert_eq!(f.status(&job), JobStatus::Stopped);
        f.machine.forget();
        f.engine.audit_networks().await.unwrap();
        assert!(f.machine.actions().is_empty());
    });
}

#[test]
fn a_full_disk_prevents_neither_quarantine_nor_shutdown() {
    run(async {
        for publication in [false, true] {
            let f = Fixture::new();
            let job = f.running("alpha", Extra::default()).await;
            f.running("beta", Extra::default()).await;
            f.ledger.full.set(true);
            f.machine.forget();
            let failed = if publication {
                f.engine().reconcile_publications("event", None, None).await
            } else {
                fs::write(f.compose_path(&job), "untrusted").unwrap();
                f.engine.pause(&job).await
            };
            assert!(failed.is_err());
            let stopped = if publication { 2 } else { 1 };
            assert_eq!(f.machine.count("stop-owned"), stopped);
            let first = f.machine.position("stop-owned").unwrap();
            let quarantined = f.machine.actions()[..first].to_vec();
            assert!(
                quarantined
                    .iter()
                    .filter(|call| **call == "quarantine")
                    .count()
                    >= stopped
            );
            assert!(!f.admitted(&job));
        }
    });
}

#[test]
fn a_waiter_follows_a_failed_change_that_replaces_the_halt_it_waited_for() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        let unit = ComposeUnit::of(&job).unwrap().unwrap();
        let plan = f.engine().guard_plan(&job, &unit).unwrap().unwrap();
        let quarantine = f.machine.hold("quarantine");
        fs::write(&unit.compose_path, "untrusted").unwrap();
        let halt = f.engine.pause(&job);
        let rest = async {
            f.machine.until("quarantine").await;
            let previous = HashMap::from([(job.job_id.clone(), plan)]);
            let failure = Fault::internal("Publication failure");
            let change =
                f.engine()
                    .halt_failed_change(std::slice::from_ref(&job), &previous, failure);
            let resume = f.engine.resume(&job);
            let release = async {
                quarantine.add_permits(1);
                eventually(|| f.machine.count("quarantine") == 2).await;
                settle().await;
                assert_eq!(f.machine.count("install"), 0);
                quarantine.add_permits(9);
            };
            futures_util::join!(change, resume, release).1
        };
        let (halted, resumed) = futures_util::future::join(halt, rest).await;
        assert!(halted.is_err() && resumed.is_err());
        assert!(!f.admitted(&job));
    });
}

#[test]
fn a_vpn_that_cannot_be_sealed_does_not_stop_the_halt() {
    run(async {
        let f = Fixture::new();
        f.engine()
            .bind_ingress(Rc::new(Host(Rc::clone(&f.machine))), None)
            .unwrap();
        assert!(
            f.engine()
                .bind_ingress(Rc::new(Host(Rc::clone(&f.machine))), None)
                .is_err()
        );
        let job = f.running("alpha", Extra::default()).await;
        assert_eq!(
            f.machine.calls.borrow().last().unwrap(),
            &("vpn-reconcile", "alpha".into())
        );
        f.machine.fail("audit", "Injected network drift");
        f.machine.fail("vpn-seal", "Injected VPN seal failure");
        f.machine.now.set(12_000);
        f.engine.audit_networks().await.unwrap();
        f.engine.drain_network_checks().await.unwrap();
        assert_eq!(f.status(&job), JobStatus::Stopped);
        let closed = f.engine.close_transports().await.unwrap_err().to_string();
        assert_eq!(closed, "Injected VPN seal failure");
    });
}
