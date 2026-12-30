//! Rejections that must precede later reads, engine calls and writes.
mod support;
use serde_json::json;
use std::rc::Rc;
use support::{FakeEngine, Host, docker_problem, refusal, run};
use tenkacloud_core::error::refuse_as;

#[test]
fn approval_checks_selection_before_snapshot_and_engine() {
    run(async {
        let mut problem = docker_problem("alpha");
        let mut definition: serde_json::Value = serde_json::from_str(&problem.definition)?;
        definition["problem"]["internetAccess"] = json!([{"id":"time","service":"app","destination":"8.8.8.8","port":443,"purpose":"Time"}]);
        problem.definition = definition.to_string().into();
        let engine = FakeEngine::with(&[]);
        engine.problems.replace(Rc::new(vec![problem]));
        let f = Host::start(engine).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{id}/internet-access/alpha");
        for (ids, status, message) in [
            (
                json!(["time", "time"]),
                400,
                "Select unique declared Internet requests.",
            ),
            (
                json!(["unknown"]),
                400,
                "Select unique declared Internet requests.",
            ),
            (
                json!(["time"]),
                409,
                "Internet approval requires a pinned catalog snapshot.",
            ),
        ] {
            assert_eq!(
                refusal(f.admin("PUT", &path, Some(json!({"requestIds":ids}))).await),
                (status, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn disabled_gate_precedes_archived_event_and_malformed_config() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{id}/progression-gate");
        let mut event = f.store.event(&id)?;
        event.status = tenkacloud_core::model::EventStatus::Archived;
        f.store.put_event(&event)?;
        let configure = || f.admin("PUT", &path, Some(json!({})));
        assert_eq!(
            refusal(configure().await),
            (
                409,
                "feature_disabled".into(),
                "Progression gate is disabled.".into()
            )
        );
        f.admin(
            "PUT",
            "/feature-flags",
            Some(json!({"key":"challengePrerequisiteGate","enabled":true})),
        )
        .await?;
        assert_eq!(
            refusal(configure().await),
            (
                409,
                "request_failed".into(),
                "An archived event cannot be edited.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn firing_requires_play_then_an_adapter_before_looking_up_the_problem() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{id}/disruptions/fire");
        let fire = || {
            f.admin("POST",&path,Some(json!({"requestId":"request1","problemId":"unknown","disruptionId":"fault","scope":"all"})))
        };
        assert_eq!(
            refusal(fire().await),
            (
                409,
                "scoring_not_started".into(),
                "scoring_not_started".into()
            )
        );
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        assert_eq!(
            refusal(fire().await),
            (
                503,
                "aws_not_configured".into(),
                "AWS disruptions are not configured.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn endpoint_checks_slot_and_url_before_scoring_window() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        let team = f.store.team(&teams[0].team_id)?;
        let mut job = f.store.event_jobs(&id)?.remove(0);
        job.unit = Some("{}".into());
        job.deployed_at = Some(1);
        job.definition=json!({"kind":"cloud","scoring":{"kind":"uptime-multi","probedSlots":[{"slot":"web","path":"/","expectStatus":[200]}],"pointsAllOk":100,"failurePenalty":0},
"endpoints":[{"slot":"web","default":{"from":"output","key":"Url"},"overridable":true},{"slot":"fixed","default":{"from":"output","key":"Url"},"overridable":false}]}).to_string().into();
        f.store.put_job(&job)?;
        for (slot, url, status, code, message) in [
            (
                "missing",
                "bad",
                404,
                "unknown_slot",
                "Unknown endpoint slot.",
            ),
            (
                "fixed",
                "bad",
                409,
                "slot_not_overridable",
                "This endpoint cannot be overridden.",
            ),
            (
                "web",
                "bad",
                400,
                "invalid_url",
                "A public HTTP(S) URL is required.",
            ),
            (
                "web",
                "https://example.org/",
                409,
                "scoring_not_active",
                "Scoring is not active.",
            ),
        ] {
            assert_eq!(
                f.host
                    .uptime_change(&team, "alpha", slot, Some(&json!(url))),
                Err(refuse_as(status, message, code))
            );
        }
        Ok(())
    });
}

#[test]
fn submission_precedes_disabled_gate_and_ctfd_precedes_invalid_config() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{id}/progression-gate");
        let mut event = f.store.event(&id)?;
        event.problems[0].runtime = Some(tenkacloud_core::model::Runtime::Submission);
        f.store.put_event(&event)?;
        let configure = || f.admin("PUT", &path, Some(json!({})));
        assert_eq!(
            refusal(configure().await),
            (
                400,
                "request_failed".into(),
                "Submission-only competitions do not support progression gates.".into()
            )
        );
        event.problems[0].runtime = None;
        event.scoring_authority = Some("ctfd".into());
        f.store.put_event(&event)?;
        f.admin(
            "PUT",
            "/feature-flags",
            Some(json!({"key":"challengePrerequisiteGate","enabled":true})),
        )
        .await?;
        assert_eq!(
            refusal(configure().await),
            (
                409,
                "request_failed".into(),
                "Configure prerequisites in CTFd for CTFd-scored events.".into()
            )
        );
        Ok(())
    });
}
