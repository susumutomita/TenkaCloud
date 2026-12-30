//! Hosting and playing decisions at the public request boundary.
mod support;
use serde_json::json;
use std::rc::Rc;
use support::{FakeEngine, Host, NoProbe, refusal, request, run};
use tenkacloud_core::{
    domain::{HostSettings, HostingDomain},
    model::{EventStatus, TeamDivision},
    practice::Practice,
};

#[test]
fn status_precedes_invalid_deployment_options_and_missing_match() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let mut event = f.store.event(&id)?;
        for (status, started, method, action, number, code, message) in [
            (
                EventStatus::Ready,
                false,
                "POST",
                "/deploy",
                409,
                "request_failed",
                "This event has already been deployed.",
            ),
            (
                EventStatus::Teardown,
                true,
                "POST",
                "/deploy",
                409,
                "request_failed",
                "This event already ran and was torn down. Create a new event to host again.",
            ),
            (
                EventStatus::Archived,
                false,
                "DELETE",
                "",
                409,
                "request_failed",
                "An archived event has no environments to remove.",
            ),
            (
                EventStatus::Teardown,
                false,
                "DELETE",
                "",
                409,
                "request_failed",
                "Every environment of this event has already been removed.",
            ),
            (
                EventStatus::Ended,
                true,
                "POST",
                "/problems/alpha/coordination/reset",
                409,
                "event_ended",
                "event_ended",
            ),
            (
                EventStatus::Ready,
                true,
                "POST",
                "/problems/alpha/coordination/reset",
                404,
                "not_found",
                "not_found",
            ),
        ] {
            event.status = status;
            event.starts_at = started.then(|| "2020-01-01T00:00:00.000Z".into());
            f.store.put_event(&event)?;
            let body = (action == "/deploy").then(|| json!({"retryFailedOnly":false}));
            assert_eq!(
                refusal(
                    f.admin(method, &format!("/events/{id}{action}"), body)
                        .await
                ),
                (number, code.into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn people_can_instruct_an_ai_team_once_before_play() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, entrants) = f.create(&["alpha"], &["red"]).await?;
        let red = &entrants[0];
        let send = || {
            f.play(
                red,
                "POST",
                "/portal/me/division/instruction",
                Some(json!({"text":"Play"})),
            )
        };
        assert_eq!(
            refusal(send().await),
            (
                404,
                "request_failed".into(),
                "Only the AI division has an instruction.".into()
            )
        );
        let mut team = f.store.team(&red.team_id)?;
        team.division = Some(TeamDivision::Ai);
        f.store.put_team(&team)?;
        assert_eq!(
            refusal(f.play(red, "POST", "/portal/me/submit-flag", None).await),
            (
                403,
                "division_read_only".into(),
                "In the AI division people only watch. Only the AI agent operates this team."
                    .into()
            )
        );
        send().await?;
        assert_eq!(
            refusal(send().await),
            (
                409,
                "instruction_already_sent".into(),
                "This team already sent its one instruction.".into()
            )
        );
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        assert_eq!(
            refusal(send().await),
            (
                409,
                "instruction_closed".into(),
                "The event has started, so no instruction can be sent.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn full_practice_precedes_creating_an_unsupported_battle() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        let mut settings = HostSettings::new("practice-host");
        settings.practice = Some(Practice {
            battle: "missing".into(),
            seats: 1,
            minutes: 5,
        });
        let host = HostingDomain::new(
            Rc::clone(&f.store),
            f.engine.clone(),
            f.platform.clone(),
            Rc::new(NoProbe),
            settings,
        )?;
        assert_eq!(
            refusal(
                host.participant(request("POST", "/portal/practice", "", None))
                    .await
            ),
            (
                503,
                "practice_full".into(),
                "Every practice seat is taken. Try again in a few minutes.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn a_verdict_cannot_overwrite_a_later_score() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        let f = Host::start(engine.clone()).await?;
        let (id, entrants) = f.create(&["alpha"], &["red"]).await?;
        let red = &entrants[0];
        let submit = || {
            f.play(
                red,
                "POST",
                "/portal/me/submit-flag",
                Some(json!({"problemId":"alpha","flag":"right"})),
            )
        };
        let mut event = f.store.event(&id)?;
        event.scoring_authority = Some("ctfd".into());
        f.store.put_event(&event)?;
        assert_eq!(
            refusal(submit().await),
            (
                409,
                "request_failed".into(),
                "Submit answers and request hints in CTFd.".into()
            )
        );
        event.scoring_authority = None;
        f.store.put_event(&event)?;
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        let store = f.store.clone();
        let mut team = store.team(&red.team_id)?;
        engine.meanwhile.replace(Some(Box::new(move || {
            team.snapshot = Some("{}".to_owned());
            store.put_team(&team).expect("save concurrent update");
        })));
        assert_eq!(
            refusal(submit().await),
            (
                409,
                "scoring_state_changed".into(),
                "The score changed while this action was checked. Try again.".into()
            )
        );
        Ok(())
    });
}
