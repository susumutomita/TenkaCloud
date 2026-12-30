//! Create, prepare, join, submit, score, restart and tear down through the same requests the
//! HTTP adapter forwards.

mod support;

use std::rc::Rc;

use serde_json::json;
use support::{FakeEngine, Host, refusal, request, run};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_sqlite::LocalDatabase;

#[test]
fn a_competition_runs_from_creation_to_teardown() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha", "beta"])).await?;
        let (event, teams) = f.create(&["alpha", "beta"], &["red", "blue"]).await?;
        let [red, blue] = teams.as_slice() else {
            panic!("two teams")
        };

        let early = f.play(
            red,
            "POST",
            "/portal/me/submit-flag",
            Some(json!({
                "problemId": "alpha", "flag": "right",
            })),
        );
        assert_eq!(refusal(early.await).1, "scoring_not_started");

        let deployed = f.deploy(&event).await?;
        assert_eq!(deployed.status, 202);
        assert_eq!(
            deployed.body,
            json!({ "eventId": event, "enqueued": 4, "skipped": 0 })
        );
        assert_eq!(f.statuses(&event)?["COMPLETE"], 4);
        let mut offsets: Vec<i64> = f
            .store
            .event_jobs(&event)?
            .iter()
            .map(|job| job.offset)
            .collect();
        offsets.sort_unstable();
        assert_eq!(offsets, [1000, 2000, 3000, 4000]);
        let detail = f
            .admin("GET", &format!("/events/{event}"), None)
            .await?
            .body;
        assert_eq!(detail["status"], "READY");
        assert!(detail["teams"][0].get("teamLoginKey").is_none());

        f.start_event(&event).await?;
        let page = f.play(red, "GET", "/portal/me", None).await?.body;
        assert_eq!(page["eventGate"], json!({ "kind": "ok" }));
        let alpha = &page["problems"][0];
        assert_eq!(alpha["status"], "COMPLETE");
        assert!(alpha.get("writeup").is_none());
        let link = alpha["stackOutputs"]["Web"].as_str().unwrap_or("");
        assert!(link.starts_with("http://gateway.test:520") && link.ends_with("/start?a=1"));

        let answer = |flag: &str| Some(json!({ "problemId": "alpha", "flag": flag }));
        let wrong = f
            .play(red, "POST", "/portal/me/submit-flag", answer("no"))
            .await?;
        // The pinned floor keeps the projected score at zero while the ledger keeps the penalty.
        assert_eq!(wrong.body, json!({ "correct": false, "totalScore": 0 }));
        let page = f.play(red, "GET", "/portal/me", None).await?.body;
        assert_eq!(page["totalScore"], 0);
        let history = f
            .play(red, "GET", "/portal/me/score-events", None)
            .await?
            .body;
        assert_eq!(history["entries"][0]["points"], -10);
        assert_eq!(history["entries"][0]["projectedTotal"], 0);
        let right = f
            .play(red, "POST", "/portal/me/submit-flag", answer("right"))
            .await?;
        assert_eq!(right.body, json!({ "correct": true, "totalScore": 90 }));

        let board = f.play(blue, "GET", "/portal/leaderboard", None).await?.body;
        assert_eq!(board["entries"][0]["teamName"], "red");
        assert_eq!(board["entries"][0]["score"], 90);
        assert_eq!(board["entries"][0]["completedProblems"], 1);
        assert_eq!(board["entries"][1]["rank"], 2);
        assert_eq!(board["entries"][1]["isMyTeam"], true);

        let removed = f.admin("DELETE", &format!("/events/{event}"), None).await?;
        assert_eq!(removed.status, 202);
        let detail = f
            .admin("GET", &format!("/events/{event}"), None)
            .await?
            .body;
        assert_eq!(detail["teardownStatus"], "in_progress");
        f.host.drain().await?;
        assert_eq!(f.statuses(&event)?["DELETED"], 4);
        assert_eq!(f.links.0.borrow().len(), 8);
        let detail = f
            .admin("GET", &format!("/events/{event}"), None)
            .await?
            .body;
        assert_eq!(detail["teardownStatus"], "complete");
        let page = f.play(red, "GET", "/portal/me", None).await?.body;
        assert_eq!(page["problems"][0]["writeup"], "answer");
        assert_eq!(page["problems"][0]["stackOutputs"], json!({}));
        Ok(())
    });
}

#[test]
fn a_restarted_host_keeps_scores_sessions_and_runtimes() {
    run(async {
        let directory = tempfile::tempdir()
            .map_err(|error| tenkacloud_core::error::Fault::internal(error.to_string()))?;
        let path = directory.path().join("hosting.sqlite");
        let open =
            || LocalDatabase::open(&path).map(|database| Rc::new(database) as Rc<dyn SqlDatabase>);
        let first = Host::start(FakeEngine::with(&["alpha"])).await?;
        let platform = Rc::clone(&first.platform);
        let f = Host::open(FakeEngine::with(&["alpha"]), open()?, platform).await?;
        let (event, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&event).await?;
        f.start_event(&event).await?;
        let submit = json!({ "problemId": "alpha", "flag": "right" });
        f.play(&teams[0], "POST", "/portal/me/submit-flag", Some(submit))
            .await?;
        let before = f.store.teams(&event)?;
        f.host.drain().await?;
        f.store.close()?;
        f.calls();

        let f = f.restart(open()?).await?;
        assert_eq!(f.calls(), ["recover alpha"]);
        assert_eq!(f.store.teams(&event)?, before);
        let board = f
            .play(&teams[0], "GET", "/portal/leaderboard", None)
            .await?
            .body;
        assert_eq!(board["entries"][0]["score"], 100);
        Ok(())
    });
}

#[test]
fn teams_and_events_cannot_reach_each_other() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = f.create(&["alpha"], &["red", "blue"]).await?;
        let (other, _) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&event).await?;
        f.deploy(&other).await?;
        f.start_event(&event).await?;

        // A login key signs in; it is never a bearer for anything else.
        let direct = request("GET", "/portal/me", &teams[0].login_key, None);
        assert_eq!(refusal(f.host.participant(direct).await).0, 401);
        let organizer = request("GET", "/portal/me", &f.organizer, None);
        assert_eq!(refusal(f.host.participant(organizer).await).0, 401);
        let participant = request("GET", "/events", &teams[0].session, None);
        assert_eq!(refusal(f.host.admin(participant).await).0, 401);

        // A job identifier is not a capability across events.
        let foreign = f.store.event_jobs(&other)?[0].job_id.clone();
        let stop = f
            .admin(
                "POST",
                &format!("/events/{event}/deployments/{foreign}/stop"),
                None,
            )
            .await;
        assert_eq!(refusal(stop).0, 404);
        let blue_job = f.store.jobs_of(&event, &teams[1].team_id)?[0]
            .job_id
            .clone();
        let logs = f
            .play(
                &teams[0],
                "GET",
                &format!("/portal/me/deploy-logs?jobId={blue_job}"),
                None,
            )
            .await;
        assert_eq!(
            refusal(logs),
            (
                403,
                "unauthorized".into(),
                "This environment does not belong to your team.".into(),
            )
        );

        // Rotating a key ends the sessions issued for the old one.
        let rotate = format!(
            "/events/{event}/teams/{}/rotate-login-key",
            teams[0].team_id
        );
        let rotated = f.admin("POST", &rotate, None).await?.body;
        assert_eq!(
            refusal(f.play(&teams[0], "GET", "/portal/me", None).await).0,
            401
        );
        let session = f
            .sign_in(rotated["teamLoginKey"].as_str().unwrap_or(""))
            .await?;
        let page = f
            .host
            .participant(request("GET", "/portal/me", &session, None))
            .await?
            .body;
        assert_eq!(page["team"]["teamId"], teams[0].team_id);
        Ok(())
    });
}

#[test]
fn one_environment_can_fail_be_retried_stopped_and_restarted() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = f.create(&["alpha"], &["red"]).await?;
        f.engine.failing.borrow_mut().insert("start".into());
        f.deploy(&event).await?;
        let detail = f
            .admin("GET", &format!("/events/{event}"), None)
            .await?
            .body;
        assert_eq!(detail["status"], "DEPLOYING");
        let view = &detail["deploymentsByProblem"]["alpha"][0];
        assert_eq!(view["status"], "FAILED");
        assert_eq!(view["error"], "start failed");
        assert_eq!(view["diagnostic"]["operation"], "start");
        let job = f.store.event_jobs(&event)?[0].clone();
        // Ownership survives the failure, so the next attempt removes the partial runtime first.
        assert!(job.unit.is_some());
        f.engine.failing.borrow_mut().clear();
        f.calls();
        let retry = Some(json!({ "retryFailedOnly": true }));
        f.admin("POST", &format!("/events/{event}/deploy"), retry)
            .await?;
        f.host.drain().await?;
        assert_eq!(f.calls(), ["stop alpha", "start alpha"]);
        f.start_event(&event).await?;

        let path = format!("/events/{event}/deployments/{}", job.job_id);
        let stopped = f.admin("POST", &format!("{path}/stop"), None).await?;
        assert_eq!(stopped.body["operation"], "stop");
        let again = f.admin("POST", &format!("{path}/restart"), None).await;
        assert_eq!(
            refusal(again).2,
            "An operation on this environment is already in progress."
        );
        f.host.drain().await?;
        let page = f.play(&teams[0], "GET", "/portal/me", None).await?.body;
        assert_eq!(page["problems"][0]["status"], "DELETED");
        assert_eq!(page["problems"][0]["stackOutputs"], json!({}));
        f.admin("POST", &format!("{path}/restart"), None).await?;
        f.host.drain().await?;
        assert_eq!(f.calls(), ["pause alpha", "resume alpha"]);
        assert_eq!(f.statuses(&event)?["COMPLETE"], 1);

        // What the engine stored while it worked outlives the operation, whatever its outcome.
        f.engine.route.replace(Some("routed".into()));
        for (operation, fails) in [("stop", false), ("restart", false), ("restart", true)] {
            if fails {
                f.engine.failing.borrow_mut().insert("resume".into());
                f.engine.route.replace(Some("failed".into()));
            }
            f.admin("POST", &format!("{path}/{operation}"), None)
                .await?;
            f.host.drain().await?;
            let unit = f.store.job(&job.job_id)?.unit;
            let expected = match (operation, fails) {
                ("stop", _) => "routed-pause",
                (_, false) => "routed-resume",
                _ => "failed-resume",
            };
            assert_eq!(unit.as_deref(), Some(expected));
        }
        Ok(())
    });
}

#[test]
fn a_freeze_hides_late_scores_and_the_end_publishes_them() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = f.create(&["alpha"], &["red", "blue"]).await?;
        f.deploy(&event).await?;
        let schedule = json!({
            "startNow": true, "durationMinutes": 30, "scoreboardFreezeMinutes": 10,
        });
        f.admin(
            "PATCH",
            &format!("/events/{event}/schedule"),
            Some(schedule),
        )
        .await?;
        f.advance(21 * 60_000);
        let submit = json!({ "problemId": "alpha", "flag": "right" });
        f.play(&teams[1], "POST", "/portal/me/submit-flag", Some(submit))
            .await?;
        let frozen = f
            .play(&teams[0], "GET", "/portal/leaderboard", None)
            .await?
            .body;
        assert_eq!(frozen["scoreboardFrozen"], true);
        assert_eq!(frozen["entries"][0]["score"], 0);
        f.advance(10 * 60_000);
        let last = f
            .play(&teams[0], "GET", "/portal/leaderboard", None)
            .await?
            .body;
        assert_eq!(last["scoreboardFrozen"], false);
        assert_eq!(last["entries"][0]["teamName"], "blue");
        let late = json!({ "problemId": "alpha", "flag": "right" });
        let late = f
            .play(&teams[0], "POST", "/portal/me/submit-flag", Some(late))
            .await;
        assert_eq!(refusal(late).1, "scoring_ended");
        Ok(())
    });
}

#[test]
fn participants_start_and_stop_their_own_on_demand_environment() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.on_demand.set(true);
        let f = Host::start(engine).await?;
        let (event, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&event).await?;
        assert!(f.calls().is_empty());
        f.start_event(&event).await?;
        let path = "/portal/me/problems/alpha/container";
        let started = f
            .play(&teams[0], "POST", &format!("{path}/start"), None)
            .await?;
        assert_eq!(started.status, 202);
        let busy = f
            .play(&teams[0], "POST", &format!("{path}/stop"), None)
            .await;
        assert_eq!(refusal(busy).1, "container_busy");
        f.host.drain().await?;
        assert_eq!(f.statuses(&event)?["COMPLETE"], 1);
        f.play(&teams[0], "POST", &format!("{path}/stop"), None)
            .await?;
        f.host.drain().await?;
        f.play(&teams[0], "POST", &format!("{path}/start"), None)
            .await?;
        f.host.drain().await?;
        assert_eq!(f.calls(), ["start alpha", "pause alpha", "resume alpha"]);
        Ok(())
    });
}
