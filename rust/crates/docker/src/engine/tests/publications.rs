use super::*;
use tenkacloud_core::engine::PublishedServiceId;

const PUBLIC: Extra = Extra {
    publications: 2,
    egress: false,
};

/// Every published service answers on one address of its environment.
fn answer(f: &Fixture) {
    let endpoints: Endpoints = Rc::new(|plan, service, port| {
        let segment = plan.segments[0].clone();
        let network = segment.ipv4.split('/').next().unwrap().to_owned();
        let (prefix, last) = network.rsplit_once('.').unwrap();
        let last: u8 = last.parse().unwrap();
        let ipv6 = segment.ipv6.replace("::/64", "::2");
        vec![PublicEndpoint {
            service: service.to_owned(),
            segment,
            addresses: vec![format!("{prefix}.{}", last + 2), ipv6],
            port,
        }]
    });
    f.machine.endpoints.replace(Some(endpoints));
}

fn published(f: &Fixture, job: &Job) -> Vec<String> {
    let unit = ComposeUnit::of(&f.ledger.job(&job.job_id))
        .unwrap()
        .unwrap();
    unit.published_service_ids.unwrap_or_default()
}

#[test]
fn a_published_service_reaches_the_other_teams_until_it_is_withdrawn() {
    run(async {
        let f = Fixture::new();
        answer(&f);
        let alpha = f.pending("alpha", PUBLIC);
        f.start(&alpha).await.0.unwrap();
        let beta = f.running("beta", Extra::default()).await;
        let publish = |service: &'static str, published: bool| {
            let context = f.context(&alpha);
            let engine = f.engine.clone();
            async move {
                engine
                    .publish_network_service(&context, "sample", service, published)
                    .await
            }
        };
        publish("public-1", true).await.unwrap();
        publish("public-0", true).await.unwrap();
        assert_eq!(published(&f, &alpha), ["public-0", "public-1"]);
        let routes = f.machine.rules.borrow()["tch-beta"].public_routes.clone();
        assert!(
            routes
                .iter()
                .any(|route| route.port == 8001 && route.from_project == "tch-beta")
        );
        let view = f
            .engine
            .network_view(&f.context(&beta), "sample")
            .await
            .unwrap();
        assert_eq!(view["shared"][0]["teamId"], "alpha");
        assert_eq!(view["shared"][0]["http"], true);
        assert_eq!(view["declared"], json!([]));
        let own = f
            .engine
            .network_view(&f.context(&alpha), "sample")
            .await
            .unwrap();
        assert_eq!(own["declared"][0]["published"], true);
        let target = PublishedServiceId {
            team_id: "alpha".into(),
            problem_id: "sample".into(),
            service_id: "public-1".into(),
        };
        let context = f.context(&beta);
        let found = f
            .engine
            .published_web_target(&context, "sample", &target)
            .await
            .unwrap();
        assert_eq!((found.port, found.job.job_id.as_str()), (8001, "alpha"));
        publish("public-1", false).await.unwrap();
        let refused = f
            .engine
            .published_web_target(&context, "sample", &target)
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("not currently published"),
            "{refused}"
        );
        let unknown = publish("ssh", true).await.unwrap_err();
        assert!(unknown.to_string().contains("declared public service"));
        // Removing the publisher first takes the routes away from everyone else.
        f.machine.forget();
        f.engine.stop(&f.ledger.job("alpha")).await.unwrap();
        assert!(f.machine.position("publish") < f.machine.position("compose-down"));
        assert!(
            f.machine.rules.borrow()["tch-beta"]
                .public_routes
                .is_empty()
        );
    });
}

#[test]
fn an_unpublishable_service_is_refused_without_halting_its_team() {
    run(async {
        let f = Fixture::new();
        let alpha = f.pending("alpha", PUBLIC);
        f.start(&alpha).await.0.unwrap();
        let context = f.context(&alpha);
        let publish = || {
            f.engine
                .publish_network_service(&context, "sample", "public-0", true)
        };
        let refused = publish().await.unwrap_err().to_string();
        assert!(refused.contains("no single running instance"), "{refused}");
        assert!(f.admitted(&alpha));
        // Only a guard that no longer verifies is a reason to halt.
        f.machine.fail("audit", "Drift");
        assert!(publish().await.is_err());
        assert!(!f.admitted(&alpha));
        assert_eq!(f.status(&alpha), JobStatus::Stopped);
        let refused = publish().await.unwrap_err().to_string();
        assert!(
            refused.contains("requires a running, isolated"),
            "{refused}"
        );
    });
}

#[test]
fn nothing_is_handed_out_while_the_rules_change() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        let mut foreign = f.running("other", Extra::default()).await;
        foreign.event_id = "another-event".into();
        f.ledger.put(foreign.clone());
        let publish = f.machine.hold("publish");
        let change = f.engine().reconcile_publications("event", None, None);
        let observe = async {
            f.machine.until("publish").await;
            assert!(!f.admitted(&job) && f.admitted(&foreign));
            let refused = f
                .engine
                .network_view(&f.context(&job), "sample")
                .await
                .unwrap_err();
            assert!(
                refused.to_string().contains("policy is changing"),
                "{refused}"
            );
            assert_eq!(f.machine.count("retain"), 0);
            publish.add_permits(1);
        };
        futures_util::future::join(change, observe).await.0.unwrap();
        assert!(f.admitted(&job));
        assert_eq!(f.machine.count("retain"), 1);
    });
}

#[test]
fn an_over_budget_change_is_refused_before_the_first_rule_moves() {
    run(async {
        for vpn in [false, true] {
            let f = Fixture::with(Some("10.247.0.0/20"), true);
            let mut jobs = Vec::new();
            let extra = Extra {
                publications: if vpn { 0 } else { 8 },
                egress: false,
            };
            for index in 0..if vpn { 1 } else { 10 } {
                jobs.push(f.running(&format!("job-{index}"), extra).await);
            }
            if vpn {
                f.engine()
                    .bind_ingress(Rc::new(Host(Rc::clone(&f.machine))), None)
                    .unwrap();
                f.machine.fail("vpn-validate", "");
            }
            answer(&f);
            let before = f.ledger.jobs().unwrap();
            f.machine.forget();
            let refused = f.engine().reconcile_publications("event", None, None).await;
            let refused = refused.unwrap_err().to_string();
            assert!(refused.contains("budget exceeded"), "{refused}");
            let changed = ["publish", "retain", "stop-owned", "quarantine"];
            assert!(
                !f.machine
                    .actions()
                    .iter()
                    .any(|call| changed.contains(call))
            );
            assert_eq!(f.ledger.jobs().unwrap(), before);
            assert!(jobs.iter().all(|job| f.admitted(job)));
        }
    });
}

#[test]
fn a_change_that_fails_halfway_halts_every_environment_it_touched() {
    run(async {
        let f = Fixture::new();
        let alpha = f.running("alpha", Extra::default()).await;
        let beta = f.running("beta", Extra::default()).await;
        f.machine.fail("publish", "Partial publication failure");
        let quarantine = f.machine.hold("quarantine");
        let change = f.engine().reconcile_publications("event", None, None);
        let rest = async {
            eventually(|| f.machine.count("quarantine") == 2).await;
            f.machine.forget();
            let resume = f.engine.resume(&alpha);
            let release = async {
                f.engine.audit_networks().await.unwrap();
                settle().await;
                assert!(f.machine.actions().is_empty());
                quarantine.add_permits(9);
            };
            futures_util::future::join(resume, release).await.0
        };
        let (changed, resumed) = futures_util::future::join(change, rest).await;
        assert!(
            changed
                .unwrap_err()
                .to_string()
                .starts_with("DMZ publication failed.")
        );
        assert!(resumed.is_err());
        f.engine.drain_network_checks().await.unwrap();
        for job in [&alpha, &beta] {
            assert!(!f.admitted(job));
            assert_eq!(f.status(job), JobStatus::Stopped);
        }
    });
}

#[test]
fn shared_views_reuse_one_audit_and_halt_only_the_environment_that_drifted() {
    run(async {
        let f = Fixture::new();
        let healthy = f.running("healthy", Extra::default()).await;
        let views = (0..20).map(|_| f.engine().shared_services("event"));
        for view in futures_util::future::join_all(views).await {
            view.unwrap();
        }
        assert_eq!(f.machine.count("audit"), 1);
        let drifted = f.running("drifted", Extra::default()).await;
        f.machine.on("audit", |project| async move {
            match project.as_str() {
                "tch-drifted" => fail!("Peer drift"),
                _ => Ok(()),
            }
        });
        assert!(f.engine().shared_services("event").await.is_err());
        assert_eq!(f.status(&drifted), JobStatus::Stopped);
        assert!(!f.admitted(&drifted) && f.admitted(&healthy));
    });
}

#[test]
fn a_view_of_a_replaced_generation_is_not_delivered() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        let audit = f.machine.hold("audit");
        let context = f.context(&job);
        let view = f.engine.network_view(&context, "sample");
        let replace = async {
            f.machine.until("audit").await;
            f.running("alpha", Extra::default()).await;
            audit.add_permits(9);
        };
        let (view, ()) = futures_util::future::join(view, replace).await;
        assert!(view.unwrap_err().to_string().contains("is changing"));
        assert!(f.admitted(&job));
    });
}

#[test]
fn a_change_waits_for_a_start_whose_transports_it_does_not_block() {
    run(async {
        let f = Fixture::new();
        f.running("alpha", Extra::default()).await;
        let ready = f.machine.hold("ready");
        let job = f.pending("beta", Extra::default());
        let port = f.web_port(&job);
        let release = async {
            f.machine.until("ready").await;
            assert_eq!(f.machine.count("relay-target"), 2);
            std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let change = f.engine().reconcile_publications("event", None, None);
            let release = async {
                settle().await;
                assert_eq!(f.machine.count("publish"), 0);
                ready.add_permits(9);
            };
            futures_util::future::join(change, release).await.0.unwrap();
        };
        let ((started, _), ()) = futures_util::future::join(f.start(&job), release).await;
        started.unwrap();
        f.engine.close_transports().await.unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    });
}
