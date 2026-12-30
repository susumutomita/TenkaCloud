//! Public errors when more than one competition rule would reject a request.
mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::{FakeEngine, Host, MASTER_KEY, docker_problem, refusal, request, run};
use tenkacloud_core::{
    auth::issue_credential,
    coordination::STATE_LIMIT,
    domain::{HostSettings, HostingDomain},
    engine::{Probe, ProbeOptions, ProbeResult},
    error::refuse_as,
    model::{Runtime, TeamDivision},
};

#[test]
fn battle_count_precedes_the_state_budget_which_precedes_duplicates() {
    run(async {
        let mut battle = docker_problem("duel");
        battle.runtime = Some(Runtime::Coordination);
        let mut definition: Value = serde_json::from_str(&battle.definition)?;
        definition["metadata"]["interTeamCoordination"] = json!({
            "stateBudget": {"baseBytes": STATE_LIMIT, "bytesPerTeam": 1}
        });
        battle.definition = definition.to_string().into();
        let engine = FakeEngine::with(&["other"]);
        Rc::make_mut(&mut engine.problems.borrow_mut()).push(battle);
        let fixture = Host::start(engine).await?;

        for (second, message) in [
            ("duel", "Choose at most one coordination Battle per event."),
            (
                "other",
                "duel exceeds the local coordination state budget for 2 teams.",
            ),
        ] {
            let body = json!({
                "name": "Cup",
                "teams": [{"internalSlug": "red"}, {"internalSlug": "blue"}],
                "problems": [{"problemId": "duel"}, {"problemId": second}, {"problemId": "other"}]
            });
            assert_eq!(
                refusal(fixture.admin("POST", "/events", Some(body)).await),
                (422, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn instruction_checks_play_then_division_then_actor_before_text() {
    run(async {
        let fixture = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = fixture.create(&["alpha"], &["red"]).await?;
        let mut team = fixture.store.team(&teams[0].team_id)?;
        let key = issue_credential(&*fixture.platform, None);
        team.agent_key = Some(key.clone());
        team.division = Some(TeamDivision::Ai);
        fixture.store.put_team(&team)?;
        let session = fixture.sign_in(&key).await?;
        let send = || {
            fixture.host.participant(request(
                "POST",
                "/portal/me/division/instruction",
                &session,
                Some(json!({"text": ""})),
            ))
        };

        assert_eq!(
            refusal(send().await),
            (
                409,
                "scoring_not_started".into(),
                "scoring_not_started".into()
            )
        );
        fixture.deploy(&event).await?;
        fixture.start_event(&event).await?;
        assert_eq!(
            refusal(send().await),
            (
                403,
                "division_forbidden".into(),
                "Only a person can send the instruction.".into()
            )
        );
        let mut team = fixture.store.team(&teams[0].team_id)?;
        team.division = Some(TeamDivision::Pair);
        fixture.store.put_team(&team)?;
        assert_eq!(
            refusal(send().await),
            (
                404,
                "request_failed".into(),
                "Only the AI division has an instruction.".into()
            )
        );
        Ok(())
    });
}

struct NamesOnly;

#[async_trait::async_trait(?Send)]
impl Probe for NamesOnly {
    fn reaches_addresses(&self) -> bool {
        false
    }

    async fn probe(&self, _: &str, _: ProbeOptions) -> ProbeResult {
        panic!("registration must not run the scoring probe")
    }
}

#[test]
fn probe_capability_is_checked_after_url_validation_and_before_scoring() {
    run(async {
        let fixture = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = fixture.create(&["alpha"], &["red"]).await?;
        fixture.deploy(&event).await?;
        let team = fixture.store.team(&teams[0].team_id)?;
        let mut job = fixture.store.event_jobs(&event)?.remove(0);
        job.unit = Some("{}".into());
        job.deployed_at = Some(1);
        job.definition = json!({
            "kind": "cloud",
            "scoring": {
                "kind": "uptime-multi",
                "probedSlots": [{"slot": "web", "path": "/", "expectStatus": [200]}],
                "pointsAllOk": 100,
                "failurePenalty": 0
            },
            "endpoints": [{
                "slot": "web",
                "default": {"from": "output", "key": "Url"},
                "overridable": true
            }]
        })
        .to_string()
        .into();
        fixture.store.put_job(&job)?;
        let host = HostingDomain::new(
            fixture.store.clone(),
            fixture.engine.clone(),
            fixture.platform.clone(),
            Rc::new(NamesOnly),
            HostSettings::new(MASTER_KEY),
        )?;

        for (url, status, code, message) in [
            (
                "http://127.0.0.1/",
                400,
                "invalid_url",
                "A public HTTP(S) URL is required.",
            ),
            (
                "https://8.8.8.8/",
                422,
                "host_name_required",
                "This service reaches an endpoint by its host name, not by an IP address.",
            ),
            (
                "https://example.org/",
                409,
                "scoring_not_active",
                "Scoring is not active.",
            ),
        ] {
            assert_eq!(
                host.uptime_change(&team, "alpha", "web", Some(&json!(url))),
                Err(refuse_as(status, message, code))
            );
        }
        Ok(())
    });
}

#[test]
fn internet_address_checks_precede_adapter_availability_and_persistence() {
    run(async {
        let mut problem = docker_problem("alpha");
        let mut definition: Value = serde_json::from_str(&problem.definition)?;
        definition["catalogSnapshot"] = json!({"digest": "pinned"});
        definition["problem"]["internetAccess"] = json!([{
            "id": "feed", "service": "web", "destination": "8.8.8.8", "port": 443, "purpose": "Feed"
        }]);
        problem.definition = definition.to_string().into();
        let engine = FakeEngine::with(&[]);
        engine.problems.replace(Rc::new(vec![problem]));
        let fixture = Host::start(engine).await?;
        let (event, _) = fixture.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{event}/internet-access/alpha");
        let approve = || fixture.admin("PUT", &path, Some(json!({"requestIds": ["feed"]})));

        fixture
            .engine
            .failing
            .borrow_mut()
            .insert("internet".into());
        assert_eq!(
            refusal(approve().await),
            (409, "request_failed".into(), "8.8.8.8 is protected.".into())
        );
        fixture.engine.failing.borrow_mut().remove("internet");
        assert_eq!(
            refusal(approve().await),
            (
                409,
                "request_failed".into(),
                "Internet exceptions need the isolated native network adapter.".into()
            )
        );
        assert!(fixture.calls().is_empty());
        let view = fixture
            .admin("GET", &format!("/events/{event}/internet-access"), None)
            .await?;
        assert_eq!(view.body["problems"][0].get("grant"), Some(&Value::Null));
        Ok(())
    });
}
