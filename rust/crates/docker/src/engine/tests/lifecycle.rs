use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::*;

#[test]
fn an_environment_is_retained_guarded_started_verified_and_removed() {
    run(async {
        let f = Fixture::new();
        let job = f.pending("alpha", Extra::default());
        let (started, retained) = f.start(&job).await;
        started.unwrap();
        let actions = f.machine.actions();
        let expected = [
            "available",
            "preflight",
            "inventory",
            "install",
            "compose-up",
            "audit",
            "relay-target",
            "relay-target",
            "ready",
            "ready",
            "audit",
        ];
        assert_eq!(actions[..expected.len()], expected);
        // Retained once before anything exists, and again with its publications.
        assert_eq!(retained.len(), 2);
        let unit = retained[0].clone().unwrap();
        let written = fs::read_to_string(&unit.compose_path).unwrap();
        let port = f.web_port(&job);
        // The host carries the traffic itself: an internal network publishes no port.
        assert!(!written.contains("ports:"));
        let secret = f.machine.variables.borrow()["FLAG_SEED"].clone();
        assert_eq!(secret.len(), 64);
        let job = f.ledger.job("alpha");
        assert_eq!(
            f.engine.surface(&job).unwrap(),
            format!("http://127.0.0.1:{port}")
        );
        let surfaces = f.engine.surfaces(&job).unwrap().unwrap();
        assert_eq!(
            surfaces,
            [("Web".into(), format!("http://127.0.0.1:{port}/app"))]
        );
        assert!(f.admitted(&job) && f.engine.network_supported(&job).unwrap());

        f.engine.pause(&job).await.unwrap();
        assert!(f.engine.surface(&job).is_err());
        assert_eq!(
            f.machine.variables.borrow()["FLAG_SEED"],
            "tenkacloud-host-stop"
        );
        f.engine.resume(&f.ledger.job("alpha")).await.unwrap();
        assert_eq!(f.machine.variables.borrow()["FLAG_SEED"], secret);
        f.machine.forget();
        f.engine.recover(&f.ledger.job("alpha")).await.unwrap();
        assert_eq!(
            f.machine.count("compose-up") + f.machine.count("compose-restart"),
            0
        );

        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert!(f.machine.position("compose-down") < f.machine.position("remove"));
        assert_eq!(
            f.machine.variables.borrow()["FLAG_SEED"],
            "tenkacloud-host-cleanup"
        );
        assert!(!unit.compose_path.parent().unwrap().exists());
        assert!(f.engine().reservations.borrow().is_empty());
    });
}

#[test]
fn what_a_container_writes_belongs_to_its_team() {
    run(async {
        let f = Fixture::with(None, false);
        let mut own = Vec::new();
        for team in ["alpha", "beta"] {
            let job = f.pending(team, Extra::default());
            f.start(&job).await.0.unwrap();
            let job = f.ledger.job(team);
            let written = fs::read_to_string(f.compose_path(&job)).unwrap();
            let copy = f.data.join("runtimes").join(team).join("writable/0");
            assert!(written.contains(&format!("{}:/state", copy.display())));
            assert!(copy.is_dir());
            own.push(copy);
        }
        fs::write(own[0].join("work"), "alpha").unwrap();
        assert!(!own[1].join("work").exists());
        f.engine.pause(&f.ledger.job("alpha")).await.unwrap();
        f.engine.resume(&f.ledger.job("alpha")).await.unwrap();
        assert_eq!(fs::read(own[0].join("work")).unwrap(), b"alpha");
        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert!(!f.data.join("runtimes/alpha").exists() && own[1].exists());
    });
}

#[test]
fn what_a_container_wrote_as_another_user_goes_with_its_environment() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", Extra::default());
        f.start(&job).await.0.unwrap();
        let written = f.data.join("runtimes/alpha/writable/0/digest");
        fs::create_dir(&written).unwrap();
        fs::write(written.join("a"), "1").unwrap();
        // Nobody but root empties this directory, as if it was one of another user.
        fs::set_permissions(&written, fs::Permissions::from_mode(0o555)).unwrap();
        let root = fs::metadata("/proc/self").unwrap().uid() == 0;
        f.machine
            .fail("empty-copies", "No container could remove it.");
        let kept = f.engine.stop(&f.ledger.job("alpha")).await;
        assert_eq!(kept.is_ok(), root, "{kept:?}");
        if let Err(fault) = kept {
            assert!(fault.to_string().contains("as an administrator"));
            f.machine.succeed("empty-copies");
            f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        }
        assert!(!f.data.join("runtimes/alpha").exists());
    });
}

#[test]
fn an_environment_of_an_earlier_host_keeps_the_mounts_it_was_created_with() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", Extra::default());
        f.start(&job).await.0.unwrap();
        let mut job = f.ledger.job("alpha");
        let mut unit: serde_json::Value = serde_json::from_str(job.unit.as_ref().unwrap()).unwrap();
        assert_eq!(
            unit.as_object_mut().unwrap().remove("ownMounts"),
            Some(true.into())
        );
        job.unit = Some(unit.to_string());
        let path = f.compose_path(&job);
        let copy = f.data.join("runtimes/alpha/writable");
        let text = fs::read_to_string(&path).unwrap();
        let earlier = text.replace(&*copy.join("0").to_string_lossy(), "./state");
        fs::write(&path, earlier).unwrap();
        fs::remove_dir_all(copy).unwrap();
        f.ledger.put(job);
        f.engine().revoke("alpha");
        f.engine.recover(&f.ledger.job("alpha")).await.unwrap();
        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert!(!f.data.join("runtimes/alpha").exists());
    });
}

#[test]
fn an_environment_without_isolation_asks_nothing_of_the_guard() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", Extra::default());
        let (started, retained) = f.start(&job).await;
        started.unwrap();
        assert_eq!(
            f.machine.actions(),
            ["available", "compose-up", "ready", "ready"]
        );
        let written = fs::read_to_string(f.compose_path(&f.ledger.job("alpha"))).unwrap();
        assert!(written.contains(&format!("127.0.0.1:{}:8080", f.web_port(&job))));
        let unit = retained[0].clone().unwrap();
        assert_eq!((unit.isolation_version, unit.network_subnets), (None, None));
        f.machine.stopped.set(true);
        let refused = f.engine.recover(&f.ledger.job("alpha")).await.unwrap_err();
        assert!(refused.to_string().contains("is not running"), "{refused}");
        f.machine.fail("compose-stop", "Synthetic stop failure");
        assert!(f.engine.pause(&f.ledger.job("alpha")).await.is_err());
        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert_eq!(f.machine.count("quarantine") + f.machine.count("remove"), 0);
    });
}

#[test]
fn a_start_refused_before_it_owns_anything_leaves_nothing_behind() {
    run(async {
        for refusal in ["available", "preflight", "inventory", "overlap", "retained"] {
            let f = Fixture::new();
            let mut job = f.pending("alpha", Extra::default());
            match refusal {
                "overlap" => f.machine.routes.borrow_mut().push("fd33::/16".into()),
                "retained" => job.unit = Some("{}".into()),
                refusal => f.machine.fail(refusal, "Synthetic refusal"),
            }
            let (started, retained) = f.start(&job).await;
            assert!(started.is_err() && retained.is_empty(), "{refusal}");
            assert_eq!(
                f.machine.count("install") + f.machine.count("compose-up"),
                0
            );
            assert!(f.engine().reservations.borrow().is_empty());
            assert!(!f.data.join("runtimes/alpha").exists());
        }
    });
}

#[test]
fn a_failed_start_removes_what_it_created() {
    run(async {
        for (failing, up) in [("install", false), ("compose-up", true), ("ready", true)] {
            let f = Fixture::new();
            f.machine.fail(failing, "Synthetic failure");
            let job = f.pending("alpha", Extra::default());
            let (started, retained) = f.start(&job).await;
            assert_eq!(started.unwrap_err().to_string(), "Synthetic failure");
            let states: Vec<&str> = retained
                .iter()
                .map(|unit| match unit {
                    None => "released",
                    Some(unit) if unit.removed() => "down",
                    Some(_) => "owned",
                })
                .collect();
            assert_eq!(states, ["owned", "down", "released"]);
            assert_eq!(f.machine.count("compose-up") > 0, up);
            assert!(f.machine.position("quarantine") < f.machine.position("compose-down"));
            assert!(f.engine().reservations.borrow().is_empty());
            assert!(!f.data.join("runtimes/alpha").exists());
            assert!(!f.admitted(&job));
        }
    });
}

#[test]
fn an_unreadable_secret_fails_the_start_and_never_replaces_the_secret() {
    run(async {
        let f = Fixture::new();
        let directory = f.data.join("runtimes/alpha/problem-secrets.key");
        tenkacloud_files::private_directory(&f.data).unwrap();
        tenkacloud_files::private_directory(&f.data.join("runtimes")).unwrap();
        tenkacloud_files::private_directory(&f.data.join("runtimes/alpha")).unwrap();
        fs::create_dir(&directory).unwrap();
        let job = f.pending("alpha", Extra::default());
        let (started, _) = f.start(&job).await;
        assert!(started.unwrap_err().to_string().contains("secret file"));
        assert_eq!(
            f.machine.count("compose-up") + f.machine.count("install"),
            0
        );
        assert!(f.engine().reservations.borrow().is_empty());
        assert!(directory.exists() && f.ledger.job("alpha").unit.is_none());
    });
}

#[test]
fn a_removal_that_failed_after_the_containers_were_gone_resumes_from_the_guard() {
    run(async {
        let f = Fixture::new();
        f.machine.fail("ready", "Never ready");
        f.machine
            .fail("remove", "Synthetic transient firewall failure");
        let job = f.pending("alpha", Extra::default());
        let refused = f.start(&job).await.0.unwrap_err().to_string();
        assert_eq!(
            refused,
            "Never ready Removing the partial environment also failed (Synthetic transient firewall failure); ownership is retained and retrying the deployment removes it first."
        );
        let retained = f.ledger.job("alpha");
        assert!(ComposeUnit::of(&retained).unwrap().unwrap().removed());
        for operation in ["recover", "resume", "pause"] {
            let refused = match operation {
                "recover" => f.engine.recover(&retained).await,
                "resume" => f.engine.resume(&retained).await,
                _ => f.engine.pause(&retained).await,
            };
            assert!(
                refused
                    .unwrap_err()
                    .to_string()
                    .contains("retry its removal")
            );
        }
        f.machine.forget();
        assert!(f.engine.stop(&retained).await.is_err());
        assert_eq!(f.machine.actions(), ["remove", "retain"]);
        assert_eq!(f.status(&retained), JobStatus::Failed);
        f.machine.succeed("remove");
        f.machine.forget();
        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert_eq!(f.machine.actions(), ["remove"]);
        assert!(!f.data.join("runtimes/alpha").exists());
    });
}

#[test]
fn a_local_docker_outage_does_not_replace_the_running_job() {
    run(async {
        let f = Fixture::new();
        let job = f.pending("alpha", Extra::default());
        f.start(&job).await.0.unwrap();
        let port = f.web_port(&job);
        let retained = f.ledger.job("alpha");
        assert!(f.engine.container_running(&retained).await.unwrap());
        f.machine.stopped.set(true);
        assert!(!f.engine.container_running(&retained).await.unwrap());
        f.machine.stopped.set(false);
        f.machine.fail("probe", crate::compose::DAEMON_UNAVAILABLE);
        assert!(f.engine.docker_unreachable().await);
        f.machine.succeed("probe");
        assert!(!f.engine.docker_unreachable().await);
        assert_eq!(f.web_port(&job), port);
    });
}

#[test]
fn a_lost_daemon_is_reported_as_itself() {
    run(async {
        let f = Fixture::new();
        f.machine
            .fail("compose-up", crate::compose::DAEMON_UNAVAILABLE);
        f.machine.fail("compose-down", "exit 1");
        let job = f.pending("alpha", Extra::default());
        let refused = f.start(&job).await.0.unwrap_err();
        assert!(crate::compose::is_daemon_unavailable(&refused));
        assert!(f.ledger.job("alpha").unit.is_some());
        // The address ranges stay reserved while something may still use them.
        assert_eq!(f.engine().reservations.borrow().len(), 1);
    });
}

#[test]
fn one_teams_start_waits_for_no_other_and_never_shares_its_addresses() {
    run(async {
        let f = Fixture::new();
        let gate = f.machine.hold("install");
        let (alpha, beta) = (
            f.pending("alpha", Extra::default()),
            f.pending("beta", Extra::default()),
        );
        let both = futures_util::future::join(f.start(&alpha), f.start(&beta));
        let release = async {
            eventually(|| f.machine.count("install") == 2).await;
            let units = [f.ledger.job("alpha"), f.ledger.job("beta")];
            let subnets = units.map(|job| ComposeUnit::of(&job).unwrap().unwrap().network_subnets);
            assert_ne!(subnets[0], subnets[1]);
            gate.add_permits(2);
        };
        let (((alpha, _), (beta, _)), ()) = futures_util::future::join(both, release).await;
        alpha.unwrap();
        beta.unwrap();
    });
}

#[test]
fn a_team_keeps_its_progress_while_its_environment_is_unavailable() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", Extra::default());
        f.start(&job).await.0.unwrap();
        let context = f.context(&job);
        let view = Value::Object(f.engine.view(&context).await.unwrap());
        assert_eq!(view["team"]["teamName"], "Team A");
        let link = format!("http://127.0.0.1:{}/app", f.web_port(&job));
        assert_eq!(view["problems"][0]["stackOutputs"]["Web"], link);
        let hint = f.engine.hint(&context, "sample", "unknown").await.unwrap();
        assert_eq!(hint.status, 404);
        f.engine.pause(&f.ledger.job("alpha")).await.unwrap();
        let view = Value::Object(f.engine.view(&context).await.unwrap());
        assert_eq!(view["problems"][0]["lifecycle"]["status"], "stopped");
        assert_eq!(view["problems"][0]["stackOutputs"], json!({}));
        let body = json!({ "problemId": "sample", "flag": "x" });
        let refused = f
            .engine
            .submit(&context, body.as_object().unwrap())
            .await
            .unwrap();
        assert_eq!(
            (refused.status, refused.body["error"].as_str()),
            (409, Some("not_running"))
        );
        assert!(f.engine.evaluate(&job, "x").await.is_err());
    });
}
