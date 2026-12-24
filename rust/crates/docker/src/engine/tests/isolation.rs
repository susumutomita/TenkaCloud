use super::*;
use crate::engine::plans::is_isolation_required;

#[test]
fn a_reachable_listener_never_runs_an_unisolated_environment() {
    run(async {
        let f = Fixture::with(None, false);
        let job = f.pending("alpha", Extra::default());
        f.start(&job).await.0.unwrap();
        let retained = f.ledger.job("alpha");
        let refused = f.engine.require_network_isolation().unwrap_err();
        assert!(is_isolation_required(&refused));
        assert!(
            refused
                .to_string()
                .contains("prevent remote hosting: sample."),
            "{refused}"
        );
        assert!(f.engine.surface(&retained).is_err() && !f.admitted(&retained));
        assert_eq!(
            f.engine.network_requirement(&job.definition).unwrap(),
            Some(1)
        );
        f.machine.forget();
        let (started, _) = f.start(&f.pending("beta", Extra::default())).await;
        assert!(is_isolation_required(&started.unwrap_err()));
        for refused in [
            f.engine.recover(&retained).await,
            f.engine.resume(&retained).await,
        ] {
            assert!(is_isolation_required(&refused.unwrap_err()));
        }
        assert!(f.machine.actions().is_empty());
        // Cleaning up stays possible.
        f.engine.stop(&retained).await.unwrap();
    });
}

#[test]
fn a_trusted_lan_gives_up_isolation_explicitly_and_only_once() {
    run(async {
        let f = Fixture::with(None, false);
        f.engine.allow_unisolated_docker_lan().unwrap();
        assert_eq!(f.engine.network_requirement(&"{}".into()).unwrap(), None);
        assert!(f.engine.require_network_isolation().is_err());
        assert!(Fixture::new().engine.allow_unisolated_docker_lan().is_err());
        f.start(&f.pending("alpha", Extra::default()))
            .await
            .0
            .unwrap();
        assert!(f.admitted(&f.ledger.job("alpha")));
    });
}

#[test]
fn an_environment_prepared_with_isolation_never_runs_without_it() {
    run(async {
        let f = Fixture::with(None, false);
        let mut job = f.pending("alpha", Extra::default());
        job.network_isolation_version = Some(1);
        let refused = f.start(&job).await.0.unwrap_err();
        assert!(is_isolation_required(&refused));
        assert!(refused.to_string().contains("Create a new event."));
        assert!(f.machine.actions().is_empty());
        // One that an earlier host left running is stopped first.
        let isolated = Fixture::new();
        let mut retained = isolated.running("beta", Extra::default()).await;
        for resume in [false, true] {
            retained.status = JobStatus::Complete;
            f.ledger.put(retained.clone());
            f.machine.forget();
            let operated = match resume {
                true => f.engine.resume(&retained).await,
                false => f.engine.recover(&retained).await,
            };
            assert!(operated.is_err());
            assert_eq!(
                f.machine.actions(),
                ["quarantine", "retain", "stop-owned", "reset", "retain"]
            );
            let halted = f.ledger.job("beta");
            assert_eq!(halted.status, JobStatus::Stopped);
            assert!(halted.error.unwrap().contains("Create a new event."));
        }
    });
}

#[test]
fn a_host_route_that_appeared_meanwhile_is_named_in_the_error() {
    run(async {
        let f = Fixture::new();
        let job = f.running("alpha", Extra::default()).await;
        let unit = ComposeUnit::of(&job).unwrap().unwrap();
        f.machine
            .routes
            .replace(unit.network_subnets.unwrap().into_values().collect());
        f.machine.forget();
        assert!(f.engine.recover(&job).await.is_err());
        let halted = f.ledger.job("alpha");
        assert_eq!(halted.status, JobStatus::Stopped);
        assert!(
            halted
                .error
                .unwrap()
                .contains("remove the conflicting host route")
        );
        assert_eq!(
            f.machine.count("install") + f.machine.count("compose-up"),
            0
        );
    });
}

#[test]
fn unreadable_publications_do_not_prevent_a_shutdown() {
    run(async {
        let f = Fixture::new();
        let mut job = f.running("alpha", Extra::default()).await;
        let mut unit: Value = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
        unit["publicNetworkRoutes"] = json!([{ "address": "10.0.0.1" }]);
        job.unit = Some(unit.to_string());
        f.ledger.put(job.clone());
        assert!(f.engine.recover(&job).await.is_err());
        assert_eq!(f.status(&job), JobStatus::Stopped);
        assert_eq!(f.machine.count("stop-owned"), 1);
    });
}
