//! A request with several defects must always fail for the same reason.
mod support;
use serde_json::json;
use support::{FakeEngine, Host, refusal, request, run};
use tenkacloud_core::model::{JobOperation, JobStatus, Runtime};

#[test]
fn coordination_checks_the_window_before_the_move_or_run() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        let mut event = f.store.event(&id)?;
        event.problems[0].runtime = Some(Runtime::Coordination);
        f.store.put_event(&event)?;
        let play = || {
            f.play(
                &teams[0],
                "POST",
                "/portal/me/coordination/op",
                Some(json!({"teamId":"other","runId":"old"})),
            )
        };
        assert_eq!(
            refusal(play().await),
            (422, "event_ended".into(), "event_ended".into())
        );
        assert_eq!(
            refusal(
                f.play(
                    &teams[0],
                    "GET",
                    "/portal/me/coordination/projection?runId=old",
                    None
                )
                .await
            ),
            (
                409,
                "request_failed".into(),
                "The event has not started.".into()
            )
        );
        event.starts_at = Some("2020-01-01T00:00:00.000Z".into());
        event.scoring_locked = true;
        f.store.put_event(&event)?;
        assert_eq!(
            refusal(play().await),
            (422, "scoring_locked".into(), "scoring_locked".into())
        );
        Ok(())
    });
}

#[test]
fn demand_checks_pending_work_before_removal() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.on_demand.set(true);
        let f = Host::start(engine).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        let mut job = f.store.event_jobs(&id)?.remove(0);
        let start = || {
            f.play(
                &teams[0],
                "POST",
                "/portal/me/problems/alpha/container/start",
                None,
            )
        };
        job.status = JobStatus::Deleted;
        job.operation = Some(JobOperation::Stop);
        f.store.put_job(&job)?;
        assert_eq!(
            refusal(start().await),
            (
                409,
                "container_busy".into(),
                "An environment operation is still in progress.".into()
            )
        );
        job.operation = None;
        f.store.put_job(&job)?;
        assert_eq!(
            refusal(start().await),
            (
                409,
                "request_failed".into(),
                "The organizer removed this environment. It cannot be reset from the portal."
                    .into()
            )
        );
        Ok(())
    });
}

#[test]
fn evaluation_checks_trust_then_body_then_authority_then_running_job() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        let evaluate = |trusted, body| {
            let mut req = request(
                "POST",
                "/portal/me/problems/alpha/evaluate",
                &teams[0].session,
                Some(body),
            );
            req.external_evaluation_trusted = trusted;
            f.host.participant(req)
        };
        for (trusted, body, status, message) in [
            (
                false,
                json!({}),
                403,
                "CTFd evaluation requires a direct private loopback connection.",
            ),
            (
                true,
                json!({}),
                400,
                "Supply only a bounded submission for this problem.",
            ),
            (
                true,
                json!({"submission":"answer"}),
                409,
                "External evaluation requires a CTFd-scored event.",
            ),
        ] {
            assert_eq!(
                refusal(evaluate(trusted, body).await),
                (status, "request_failed".into(), message.into())
            );
        }
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        let mut event = f.store.event(&id)?;
        event.scoring_authority = Some("ctfd".into());
        f.store.put_event(&event)?;
        assert_eq!(
            refusal(evaluate(true, json!({"submission":"answer"})).await),
            (
                409,
                "request_failed".into(),
                "This runtime does not support external scoring.".into()
            )
        );
        let mut job = f.store.event_jobs(&id)?.remove(0);
        job.status = JobStatus::Stopped;
        f.store.put_job(&job)?;
        assert_eq!(
            refusal(evaluate(true, json!({"submission":"answer"})).await),
            (
                409,
                "request_failed".into(),
                "This team has no running Docker environment for this problem.".into()
            )
        );
        Ok(())
    });
}
