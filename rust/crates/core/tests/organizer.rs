//! What an organizer can do with an event, and what is refused before anything changes.

mod support;

use serde_json::{Value, json};
use support::{Entrant, FakeEngine, Host, refusal, request, run};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::iso;

async fn begun(engine: std::rc::Rc<FakeEngine>) -> Result<(Host, String, Vec<Entrant>)> {
    let f = Host::start(engine).await?;
    let (event, teams) = f.create(&["alpha"], &["red", "blue"]).await?;
    f.deploy(&event).await?;
    f.start_event(&event).await?;
    Ok((f, event, teams))
}

fn answer(flag: &str) -> Option<Value> {
    Some(json!({ "problemId": "alpha", "flag": flag }))
}

#[test]
fn an_event_that_cannot_be_played_is_refused_at_its_creation() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha", "beta"])).await?;
        let base = json!({
            "name": "Match", "teams": [{ "internalSlug": "red" }],
            "problems": [{ "problemId": "alpha" }],
        });
        let many = |count: usize| -> Value {
            let teams = (0..count).map(|index| json!({ "internalSlug": format!("t{index}") }));
            teams.collect()
        };
        for (key, value, status, message) in [
            ("name", json!(" "), 400, "name"),
            ("teams", json!([]), 400, "Choose 1–40 teams."),
            ("teams", many(41), 400, "Choose 1–40 teams."),
            (
                "teams",
                json!([{ "internalSlug": "Red" }]),
                400,
                "Use lowercase letters",
            ),
            (
                "teams",
                json!([{ "internalSlug": "red" }, { "internalSlug": "red" }]),
                400,
                "Duplicate team slug.",
            ),
            (
                "teams",
                json!([{ "internalSlug": "red", "division": "ai" }]),
                400,
                "Only an event with divisions",
            ),
            (
                "problems",
                json!([]),
                400,
                "Choose at least one supported problem.",
            ),
            (
                "problems",
                json!([{ "problemId": "gamma" }]),
                422,
                "Problem is not supported by local hosting: gamma",
            ),
            (
                "problems",
                json!([{ "problemId": "alpha" }, { "problemId": "alpha" }]),
                400,
                "Duplicate problem.",
            ),
            (
                "scoringAuthority",
                json!("me"),
                400,
                "Invalid scoring authority.",
            ),
            (
                "scoringAuthority",
                json!("ctfd"),
                422,
                "CTFd scoring requires",
            ),
            (
                "divisions",
                json!({ "agentModel": "m", "agentBudget": "b" }),
                422,
                "Divisions need uptime-scored recovery Battles",
            ),
        ] {
            let mut body = base.clone();
            body[key] = value;
            let (got, _, text) = refusal(f.admin("POST", "/events", Some(body)).await);
            assert_eq!(got, status, "{key}: {text}");
            assert!(text.contains(message), "{text}");
        }
        let mut crowded = base.clone();
        crowded["teams"] = many(21);
        crowded["problems"] = json!([{ "problemId": "alpha" }, { "problemId": "beta" }]);
        let (status, _, text) = refusal(f.admin("POST", "/events", Some(crowded.clone())).await);
        assert_eq!(status, 422);
        assert!(text.contains("at most 40 simultaneous"), "{text}");
        let events = f.admin("GET", "/events", None).await?.body;
        assert_eq!(events["items"], json!([]));

        // Environments that start on demand need no place for all of them at once.
        f.engine.on_demand.set(true);
        let created = f.admin("POST", "/events", Some(crowded)).await?;
        assert_eq!(created.status, 201);
        assert_eq!(created.body["teams"].as_array().map(Vec::len), Some(21));
        Ok(())
    });
}

#[test]
fn a_schedule_is_checked_as_a_whole_and_follows_the_host_clock() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{event}/schedule");
        let early = f.admin("PATCH", &path, Some(json!({ "startNow": true })));
        assert_eq!(
            refusal(early.await).2,
            "Deploy the event before scheduling it."
        );
        f.deploy(&event).await?;
        let later = |minutes: i64| iso(support::START + minutes * 60_000);
        for (body, status) in [
            (json!({ "startNow": false }), 400),
            (json!({ "startNow": true, "startsAt": later(5) }), 400),
            (json!({ "startNow": true, "durationMinutes": 4 }), 400),
            (json!({ "startNow": true, "durationMinutes": 30.5 }), 400),
            (json!({ "durationMinutes": 30 }), 400),
            (
                json!({ "startNow": true, "durationMinutes": 30, "endsAt": later(9) }),
                400,
            ),
            (json!({ "startsAt": "2026-10-03 00:00" }), 400),
            (json!({ "startsAt": "2026-10-03T00:00:00" }), 400),
            (json!({ "startsAt": later(30), "endsAt": later(30) }), 400),
            (
                json!({ "startsAt": later(5), "scoreboardFreezeMinutes": 181 }),
                400,
            ),
            // Automatic schedules belong to the shared service.
            (json!({ "deployAt": later(5) }), 422),
        ] {
            let refused = refusal(f.admin("PATCH", &path, Some(body.clone())).await);
            assert_eq!(refused.0, status, "{body}");
        }
        assert_eq!(f.store.event(&event)?.starts_at, None);

        f.advance(1234);
        let body = json!({ "startNow": true, "durationMinutes": 10, "scoreboardFreezeMinutes": 0 });
        let set = f.admin("PATCH", &path, Some(body)).await?.body;
        let now = support::START + 1234;
        assert_eq!(
            set,
            json!({
                "startsAt": iso(now), "endsAt": iso(now + 600_000), "updatedDeployments": 1,
            })
        );
        // An offset names the same moment.
        let zoned = json!({ "endsAt": "2026-10-03T10:00:00+09:00" });
        let set = f.admin("PATCH", &path, Some(zoned)).await?.body;
        assert_eq!(set["endsAt"], "2026-10-03T01:00:00.000Z");
        Ok(())
    });
}

#[test]
fn a_locked_or_ended_event_takes_no_more_answers_and_keeps_its_history() {
    run(async {
        let (f, event, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let submit = |flag| f.play(&teams[0], "POST", "/portal/me/submit-flag", answer(flag));
        submit("no").await?;
        let lock = format!("/events/{event}/lock-scoring");
        let locked = f.admin("POST", &lock, None).await?.body;
        assert_eq!(
            locked,
            json!({ "scoringLocked": true, "scoringLockedAt": iso(support::START) })
        );
        f.advance(60_000);
        // The first lock counts.
        assert_eq!(f.admin("POST", &lock, None).await?.body, locked);
        assert_eq!(refusal(submit("right").await).1, "scoring_locked");
        let page = f.play(&teams[0], "GET", "/portal/me", None).await?.body;
        assert_eq!(page["eventGate"]["kind"], "scoring_locked");
        assert_eq!(
            f.admin("DELETE", &lock, None).await?.body,
            json!({ "scoringLocked": false })
        );
        submit("right").await?;

        let archive = format!("/events/{event}/archive");
        assert_eq!(refusal(f.admin("POST", &archive, None).await).0, 409);
        let end = format!("/events/{event}/end");
        let ended = f.admin("POST", &end, None).await?.body;
        assert_eq!(ended["endsAt"], iso(support::START + 60_000));
        f.advance(60_000);
        assert_eq!(f.admin("POST", &end, None).await?.body, ended);
        assert_eq!(refusal(submit("right").await).1, "scoring_ended");
        let remain = refusal(f.admin("POST", &archive, None).await);
        assert_eq!((remain.0, &*remain.1), (409, "environments_remain"));

        f.admin("DELETE", &format!("/events/{event}"), None).await?;
        f.host.drain().await?;
        f.admin("POST", &archive, None).await?;
        assert_eq!(
            refusal(f.admin("POST", &lock, None).await).2,
            "Event is not lockable."
        );
        let ending = refusal(f.admin("POST", &end, None).await);
        assert_eq!(ending.2, "Only a ready or ended event can end.");

        // The organizer still sees how every team came to its score.
        let detail = format!("/events/{event}?withScoreEvents=true");
        let detail = f.admin("GET", &detail, None).await?.body;
        assert_eq!(detail["teardownStatus"], "complete");
        assert_eq!(detail["cloudChargesPossible"], false);
        assert_eq!(detail["status"], "ARCHIVED");
        let timelines = detail["scoreEventsByTeam"].as_array().cloned();
        let red = timelines.unwrap_or_default().into_iter();
        let red = red
            .filter(|each| each["teamId"] == teams[0].team_id)
            .collect::<Vec<_>>();
        assert_eq!(red[0]["projectedTotal"], 90);
        assert_eq!(red[0]["projectedByProblem"], json!({ "alpha": 90 }));
        assert_eq!(red[0]["events"].as_array().map(Vec::len), Some(2));
        Ok(())
    });
}

#[test]
fn a_notice_reaches_every_team_of_its_event_and_no_other() {
    run(async {
        let (f, event, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let (_, others) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{event}/notifications");
        for body in [
            json!({ "title": "", "body": "text" }),
            json!({ "title": "Soon", "body": "x".repeat(2001) }),
            json!({ "title": "Soon", "body": "text", "severity": "fatal" }),
        ] {
            assert_eq!(refusal(f.admin("POST", &path, Some(body)).await).0, 400);
        }
        let first = json!({ "title": "Break", "body": "Ten minutes." });
        f.admin("POST", &path, Some(first)).await?;
        f.advance(1000);
        let second = json!({ "title": "Late", "body": "Save.", "severity": "warning" });
        let sent = f.admin("POST", &path, Some(second)).await?.body;
        for team in &teams {
            let page = f
                .play(team, "GET", "/portal/me/notifications", None)
                .await?;
            let items = page.body["items"].as_array().cloned().unwrap_or_default();
            assert_eq!(items.len(), 2);
            let late = items.iter().find(|each| each["title"] == "Late");
            let late = late.cloned().unwrap_or_default();
            assert_eq!(late["severity"], "warning");
            assert_eq!(late["notificationId"], sent["notificationId"]);
        }
        let other = f.play(&others[0], "GET", "/portal/me/notifications", None);
        assert_eq!(other.await?.body["items"], json!([]));
        // The same answer tells a page that waits that the event has changed.
        let stands = async || {
            let page = f.play(&teams[0], "GET", "/portal/me/notifications", None);
            Ok::<_, tenkacloud_core::error::Fault>(page.await?.body["event"].clone())
        };
        let playing = stands().await?;
        assert_eq!(playing["status"], "READY");
        assert!(playing["startsAt"].is_string());
        f.admin("POST", &format!("/events/{event}/end"), None)
            .await?;
        let over = stands().await?;
        assert_eq!(over["status"], "ENDED");
        assert_ne!(over, playing);
        Ok(())
    });
}

#[test]
fn a_team_names_itself_and_nobody_else() {
    run(async {
        let (f, _, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let rename = |name: Value| {
            f.play(
                &teams[0],
                "PATCH",
                "/portal/me",
                Some(json!({ "teamName": name })),
            )
        };
        assert_eq!(refusal(rename(json!("")).await).0, 400);
        assert_eq!(refusal(rename(json!("x".repeat(81))).await).0, 400);
        let page = rename(json!("Red Pandas")).await?.body;
        assert_eq!(page["team"]["teamName"], "Red Pandas");
        let board = f
            .play(&teams[1], "GET", "/portal/leaderboard", None)
            .await?
            .body;
        let names: Vec<_> = board["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| entry["teamName"].clone())
            .collect();
        assert!(names.contains(&json!("Red Pandas")) && names.contains(&json!("blue")));
        Ok(())
    });
}

#[test]
fn an_answer_names_neither_its_team_nor_its_event() {
    run(async {
        let (f, event, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let submit = |body: Value| f.play(&teams[0], "POST", "/portal/me/submit-flag", Some(body));
        for body in [
            json!({ "problemId": "alpha" }),
            json!({ "flag": "right" }),
            json!({ "problemId": "alpha", "flag": 5 }),
            json!({ "problemId": "alpha", "flag": "right", "teamId": teams[1].team_id }),
            json!({ "problemId": "alpha", "flag": "right", "eventId": event }),
        ] {
            assert_eq!(refusal(submit(body).await).0, 400);
        }
        for (method, path) in [
            ("POST", "/portal/me/problems/alpha/reset"),
            ("PUT", "/portal/me"),
            ("GET", "/portal/me/secrets"),
        ] {
            assert_eq!(
                refusal(f.play(&teams[0], method, path, None).await).0,
                404,
                "{path}"
            );
        }
        assert_eq!(f.store.team(&teams[1].team_id)?.score.0, 0.0);
        Ok(())
    });
}

#[test]
fn an_environment_that_went_away_during_a_check_awards_nothing() {
    run(async {
        let (f, event, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let submit = || f.play(&teams[0], "POST", "/portal/me/submit-flag", answer("right"));
        let store = std::rc::Rc::clone(&f.store);
        let job = f.store.jobs_of(&event, &teams[0].team_id)?[0].clone();
        let gone = tenkacloud_core::model::Job {
            status: tenkacloud_core::model::JobStatus::Failed,
            ..job.clone()
        };
        f.engine.meanwhile.replace(Some(Box::new(move || {
            store
                .put_job(&gone)
                .unwrap_or_else(|error| panic!("{error}"));
        })));
        assert_eq!(refusal(submit().await).0, 409);
        assert_eq!(
            refusal(submit().await).2,
            "This team's problem environment is not running."
        );
        f.store.put_job(&job)?;

        // Another answer of the same team that was counted first.
        let store = std::rc::Rc::clone(&f.store);
        let id = teams[0].team_id.clone();
        f.engine.meanwhile.replace(Some(Box::new(move || {
            let changed = store.team(&id).and_then(|mut team| {
                team.score_events.insert(
                    0,
                    tenkacloud_core::model::ScoreEvent::new(
                        "job",
                        "alpha",
                        "hint",
                        -5.0,
                        "now".into(),
                    ),
                );
                store.put_team(&team)
            });
            changed.unwrap_or_else(|error| panic!("{error}"));
        })));
        assert_eq!(refusal(submit().await).1, "scoring_state_changed");

        // An event that ended meanwhile.
        let store = std::rc::Rc::clone(&f.store);
        f.engine.meanwhile.replace(Some(Box::new(move || {
            let changed = store.event(&event).and_then(|mut event| {
                event.ends_at = event.starts_at.clone();
                store.put_event(&event)
            });
            changed.unwrap_or_else(|error| panic!("{error}"));
        })));
        assert_eq!(refusal(submit().await).1, "scoring_ended");
        assert_eq!(f.store.team(&teams[0].team_id)?.score_events.len(), 1);
        Ok(())
    });
}

#[test]
fn ctfd_scores_its_own_events_through_a_trusted_connection_only() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.on_demand.set(true);
        engine.extras.set(true);
        let f = Host::start(engine).await?;
        let listed = f.admin("GET", "/host/catalog", None).await?.body;
        assert_eq!(listed["items"][0]["supportsCtfd"], true);
        // A host without Docker, as one on a cloud is, never offers it.
        f.engine.extras.set(false);
        let listed = f.admin("GET", "/host/catalog", None).await?.body;
        assert_eq!(listed["items"][0]["supportsCtfd"], Value::Null);
        f.engine.extras.set(true);
        let body = json!({
            "name": "Match", "teams": [{ "internalSlug": "red" }],
            "problems": [{ "problemId": "alpha" }], "scoringAuthority": "ctfd",
        });
        let created = f.admin("POST", "/events", Some(body)).await?.body;
        let event = created["eventId"].as_str().unwrap_or("").to_owned();
        let key = created["teams"][0]["teamLoginKey"].as_str().unwrap_or("");
        let team = Entrant {
            team_id: String::new(),
            login_key: key.to_owned(),
            session: f.sign_in(key).await?,
        };
        f.deploy(&event).await?;
        f.start_event(&event).await?;
        let evaluate = |submission: Value, trusted: bool| {
            let path = "/portal/me/problems/alpha/evaluate";
            let mut request = request("POST", path, &team.session, Some(submission));
            request.external_evaluation_trusted = trusted;
            f.host.participant(request)
        };
        let right = || json!({ "submission": "right" });
        assert_eq!(refusal(evaluate(right(), false).await).0, 403);
        let stopped = refusal(evaluate(right(), true).await);
        assert_eq!(
            stopped.2,
            "This team has no running Docker environment for this problem."
        );
        f.play(
            &team,
            "POST",
            "/portal/me/problems/alpha/container/start",
            None,
        )
        .await?;
        f.host.drain().await?;
        assert_eq!(
            evaluate(right(), true).await?.body,
            json!({ "correct": true })
        );
        let wrong = evaluate(json!({ "submission": "no" }), true).await?;
        assert_eq!(wrong.body, json!({ "correct": false }));
        for body in [json!({}), json!({ "submission": "right", "teamId": "x" })] {
            assert_eq!(refusal(evaluate(body, true).await).0, 400);
        }
        // The host keeps no score of its own there.
        let submit = f.play(&team, "POST", "/portal/me/submit-flag", answer("right"));
        assert_eq!(
            refusal(submit.await).2,
            "Submit answers and request hints in CTFd."
        );
        Ok(())
    });
}

#[test]
fn an_older_ctfd_event_is_not_judged_after_its_environment_was_replaced() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.extras.set(true);
        let (f, event, teams) = begun(engine).await?;
        let evaluate = || {
            let path = "/portal/me/problems/alpha/evaluate";
            let body = Some(json!({ "submission": "right" }));
            let mut request = request("POST", path, &teams[0].session, body);
            request.external_evaluation_trusted = true;
            f.host.participant(request)
        };
        let refused = refusal(evaluate().await);
        assert_eq!(
            refused.2,
            "External evaluation requires a CTFd-scored event."
        );
        let mut stored = f.store.event(&event)?;
        stored.scoring_authority = Some("ctfd".into());
        f.store.put_event(&stored)?;
        let store = std::rc::Rc::clone(&f.store);
        let job = f.store.jobs_of(&event, &teams[0].team_id)?[0].clone();
        f.engine.meanwhile.replace(Some(Box::new(move || {
            let replaced = tenkacloud_core::model::Job {
                unit: Some("another".into()),
                ..job
            };
            store
                .put_job(&replaced)
                .unwrap_or_else(|error| panic!("{error}"));
        })));
        let refused = refusal(evaluate().await);
        assert_eq!(refused.2, "The environment changed during evaluation.");
        Ok(())
    });
}
