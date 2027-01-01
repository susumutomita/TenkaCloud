//! Public refusal order and the SQLite work done by one local competition.
mod support;
use serde_json::json;
use std::{cell::Cell, rc::Rc};
use support::{FakeEngine, Host, TestPlatform, docker_problem, refusal, run};
use tenkacloud_core::{
    db::{Row, SqlDatabase, SqlValue, integer},
    error::Result,
    model::Runtime,
};
use tenkacloud_sqlite::LocalDatabase;

#[test]
fn creation_checks_the_roster_before_duplicates_and_capacity_before_team_details() {
    run(async {
        let engine = FakeEngine::with(&["alpha", "beta"]);
        let mut duel = docker_problem("duel");
        duel.runtime = Some(Runtime::Coordination);
        Rc::make_mut(&mut engine.problems.borrow_mut()).push(duel);
        let f = Host::start(engine).await?;
        for (ids, count, status, message) in [
            (
                vec!["duel", "duel"],
                1,
                422,
                "Choose at most one coordination Battle per event.",
            ),
            (vec!["alpha", "alpha"], 21, 400, "Duplicate problem."),
            (
                vec!["alpha", "beta"],
                21,
                422,
                "Local hosting supports at most 40 simultaneous team/problem environments.",
            ),
            (vec!["alpha", "alpha"], 0, 400, "Choose 1–40 teams."),
        ] {
            let body = json!({"name":"Cup","teams":vec![json!({});count],"problems":ids.iter().map(|id|json!({"problemId":id})).collect::<Vec<_>>()});
            assert_eq!(
                refusal(f.admin("POST", "/events", Some(body)).await),
                (status, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn scheduling_reports_status_then_keys_then_length_then_order_then_freeze() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{id}/schedule");
        let change = |body| f.admin("PATCH", &path, Some(body));
        let bad = json!({"deployAt":false,"startNow":false});
        assert_eq!(
            refusal(change(bad.clone()).await),
            (
                409,
                "request_failed".into(),
                "Deploy the event before scheduling it.".into()
            )
        );
        f.deploy(&id).await?;
        for (body, status, message) in [
            (
                bad,
                422,
                "Automatic deploy/teardown schedules are not supported locally.",
            ),
            (
                json!({"startNow":false,"durationMinutes":0}),
                400,
                "startNow must be true.",
            ),
            (
                json!({"startNow":true,"startsAt":false,"durationMinutes":0}),
                400,
                "Choose startNow or startsAt, not both.",
            ),
            (
                json!({"durationMinutes":0,"endsAt":false}),
                400,
                "The match length must be a whole number of minutes from 5 to 240.",
            ),
            (
                json!({"durationMinutes":10,"endsAt":false}),
                400,
                "A match length can only be chosen when starting now.",
            ),
            (
                json!({"startNow":true,"durationMinutes":10,"endsAt":false}),
                400,
                "Choose a match length or an end time, not both.",
            ),
            (
                json!({"startsAt":"2025-05-05T00:00:00.000Z","endsAt":"2025-05-05T00:00:00.000Z","scoreboardFreezeMinutes":181}),
                400,
                "The end must be after the start.",
            ),
            (
                json!({"scoreboardFreezeMinutes":181}),
                400,
                "Freeze minutes must be an integer from 0 to 180.",
            ),
        ] {
            assert_eq!(
                refusal(change(body).await),
                (status, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}

struct Measured {
    db: LocalDatabase,
    reads: Cell<usize>,
}
impl SqlDatabase for Measured {
    fn exec(&self, sql: &str) -> Result<()> {
        self.db.exec(sql)
    }
    fn close(&self) -> Result<()> {
        self.db.close()
    }
    fn query(&self, sql: &str, args: &[SqlValue]) -> Result<Vec<Row>> {
        let rows = self.db.query(sql, args)?;
        self.reads.set(self.reads.get() + rows.len());
        Ok(rows)
    }
}
impl Measured {
    fn changes(&self) -> Result<i64> {
        let rows = self.db.query("SELECT total_changes()", &[])?;
        integer(&rows[0], 0)
    }
}
#[test]
fn rows_returned_and_changed_per_request() {
    run(async {
        let db = Rc::new(Measured {
            db: LocalDatabase::memory()?,
            reads: Cell::new(0),
        });
        let f = Host::open(
            FakeEngine::with(&["alpha"]),
            db.clone(),
            TestPlatform::start(),
        )
        .await?;
        let mut counts = Vec::new();
        macro_rules! measure {
            ($request:expr) => {{
                db.reads.set(0);
                let before = db.changes()?;
                let response = $request.await?;
                counts.push((db.reads.get(), db.changes()? - before));
                response
            }};
        }
        let body = json!({
            "name": "Cup", "teams": [{"internalSlug": "red"}],
            "problems": [{"problemId":"alpha"}]
        });
        let created = measure!(f.admin("POST", "/events", Some(body)));
        let event = created.body["eventId"].as_str().unwrap_or_default();
        let team = &created.body["teams"][0];
        let login_key = team["teamLoginKey"].as_str().unwrap_or_default().to_owned();
        let entrant = support::Entrant {
            team_id: team["teamId"].as_str().unwrap_or_default().to_owned(),
            session: f.sign_in(&login_key).await?,
            login_key,
        };
        f.deploy(event).await?;
        measure!(f.start_event(event));
        measure!(f.play(
            &entrant,
            "POST",
            "/portal/me/submit-flag",
            Some(json!({"problemId":"alpha","flag":"right"}))
        ));
        measure!(f.play(&entrant, "GET", "/portal/me", None));
        assert_eq!(counts, [(3, 2), (7, 1), (10, 2), (14, 0)]);
        Ok(())
    });
}

#[test]
fn ending_locking_and_archiving_have_distinct_preconditions() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        for (action, message) in [
            ("end", "Only a ready or ended event can end."),
            ("lock-scoring", "Event is not lockable."),
            ("archive", "Event is not archivable."),
        ] {
            if action == "archive" {
                f.deploy(&id).await?;
            }
            assert_eq!(
                refusal(
                    f.admin("POST", &format!("/events/{id}/{action}"), None)
                        .await
                ),
                (409, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn on_demand_capacity_is_checked_before_slugs() {
    run(async {
        let names: Vec<_> = (0..13).map(|i| format!("p{i}")).collect();
        let engine = FakeEngine::with(&names.iter().map(String::as_str).collect::<Vec<_>>());
        engine.on_demand.set(true);
        let f = Host::start(engine).await?;
        let body = json!({"name":"Cup","teams":vec![json!({});40],"problems":names.iter().map(|id|json!({"problemId":id})).collect::<Vec<_>>()});
        assert_eq!(
            refusal(f.admin("POST", "/events", Some(body)).await),
            (
                422,
                "request_failed".into(),
                "Choose at most 512 team/problem entries per event.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn ordinary_events_do_not_acquire_the_local_play_marker_from_request_fields() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/events",
                Some(json!({
                    "name":"Ordinary tournament",
                    "teams":[{"internalSlug":"solo"}],
                    "problems":[{"problemId":"alpha"}],
                    "localPlay":true,
                })),
            )
            .await?
            .body;
        let id = created["eventId"].as_str().expect("event id");
        assert!(created.get("localPlay").is_none());
        let detail = f.admin("GET", &format!("/events/{id}"), None).await?.body;
        assert!(detail.get("localPlay").is_none());
        let listed = f.admin("GET", "/events", None).await?.body;
        assert!(listed["items"][0].get("localPlay").is_none());
        Ok(())
    });
}

#[test]
fn local_play_is_started_by_host_and_ordinary_events_are_left_alone() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let (ordinary, _) = f.create(&["alpha"], &["red"]).await?;
        let play = json!({"problemId":"alpha"});
        let created = f
            .admin("POST", "/host/local-play", Some(play.clone()))
            .await?;
        assert_eq!(created.status, 201);
        let id = created.body["eventId"].as_str().expect("event id");
        assert_eq!(created.body["localPlay"], true);
        assert_eq!(
            refusal(
                f.admin("POST", "/host/local-play", Some(play.clone()))
                    .await
            )
            .1,
            "local_play_active"
        );
        // No browser has asked to prepare or start it.
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let event = f.store.event(id)?;
        assert_eq!(event.status, tenkacloud_core::model::EventStatus::Ready);
        assert_eq!(event.ends().unwrap() - event.starts().unwrap(), 30 * 60_000);
        f.advance(30 * 60_000);
        f.host.local_play_tick()?;
        assert!(!f.store.event(id)?.ended_by_player);
        f.host.drain().await?;
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Archived
        );
        assert_eq!(
            f.store.event(&ordinary)?.status,
            tenkacloud_core::model::EventStatus::Draft
        );
        assert_eq!(
            f.admin("POST", "/host/local-play", Some(play))
                .await?
                .status,
            201
        );
        Ok(())
    });
}

#[test]
fn ending_a_local_game_is_distinct_from_reaching_the_deadline() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().unwrap();
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        f.advance(5_000);
        f.admin("POST", &format!("/events/{id}/local-play/end"), None)
            .await?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let read = f.admin("GET", "/host/local-play", None).await?;
        assert_eq!(read.body["attempts"][0]["endedByPlayer"], true);
        Ok(())
    });
}

#[test]
fn local_play_creation_is_unavailable_on_other_host_types() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        assert_eq!(
            refusal(
                f.admin(
                    "POST",
                    "/host/local-play",
                    Some(json!({"problemId":"alpha"}))
                )
                .await
            )
            .0,
            403
        );
        assert_eq!(
            f.admin("GET", "/events", None).await?.body["items"],
            json!([])
        );
        Ok(())
    });
}

#[test]
fn local_play_extension_and_end_are_durable_and_only_apply_to_local_play() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let (ordinary, _) = f.create(&["alpha"], &["red"]).await?;
        for action in ["extend", "end"] {
            assert_eq!(
                refusal(
                    f.admin(
                        "POST",
                        &format!("/events/{ordinary}/local-play/{action}"),
                        None
                    )
                    .await
                )
                .0,
                403
            );
        }
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().expect("event id");
        let extend = format!("/events/{id}/local-play/extend");
        assert_eq!(refusal(f.admin("POST", &extend, None).await).0, 409);
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let end = f.store.event(id)?.ends().unwrap();
        f.advance(20 * 60_000);
        assert_eq!(f.admin("POST", &extend, None).await?.status, 200);
        let extended = f.store.event(id)?;
        assert_eq!(extended.ends(), Some(end + 30 * 60_000));
        assert_eq!(extended.teardown_at, extended.ends_at);
        f.advance(10 * 60_000);
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Ready
        );
        assert_eq!(
            f.admin("POST", &format!("/events/{id}/local-play/end"), None)
                .await?
                .status,
            202
        );
        f.host.drain().await?;
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Archived
        );
        assert_eq!(refusal(f.admin("POST", &extend, None).await).0, 409);
        assert_eq!(
            f.store.event(&ordinary)?.status,
            tenkacloud_core::model::EventStatus::Draft
        );
        Ok(())
    });
}

#[test]
fn completing_local_play_removes_the_lab_and_keeps_the_score_without_a_browser() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().expect("event id");
        let team = &created.body["teams"][0];
        let login_key = team["teamLoginKey"].as_str().unwrap().to_owned();
        let entrant = support::Entrant {
            team_id: team["teamId"].as_str().unwrap().to_owned(),
            session: f.sign_in(&login_key).await?,
            login_key,
        };
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let initial = f.play(&entrant, "GET", "/portal/me", None).await?.body;
        assert_eq!(initial["localPlay"], true);
        assert_eq!(initial["localPlayFinished"], false);
        let deadline = f.store.event(id)?.ends().unwrap();
        assert_eq!(
            f.play(&entrant, "POST", "/portal/me/local-play/extend", None)
                .await?
                .status,
            200
        );
        assert_eq!(f.store.event(id)?.ends(), Some(deadline + 30 * 60_000));
        f.play(
            &entrant,
            "POST",
            "/portal/me/submit-flag",
            Some(json!({"problemId":"alpha", "flag":"right"})),
        )
        .await?;
        assert_eq!(f.store.team(&entrant.team_id)?.score.0, 100.0);
        assert_eq!(
            f.play(&entrant, "GET", "/portal/me", None).await?.body["localPlayFinished"],
            true
        );
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Archived
        );
        let saved = f.store.team(&entrant.team_id)?;
        assert_eq!(saved.score.0, 100.0);
        assert_eq!(saved.completed_problems, 1);
        let listed = f.admin("GET", "/host/local-play", None).await?.body;
        assert_eq!(listed["attempts"].as_array().unwrap().len(), 1);
        let attempt = &listed["attempts"][0];
        assert_eq!(attempt["phase"], "solved");
        assert_eq!(attempt["score"], 100.0);
        assert_eq!(attempt["active"], false);
        assert!(attempt.get("teamLoginKey").is_none());
        assert!(
            f.store
                .event_jobs(id)?
                .iter()
                .all(|job| job.status == tenkacloud_core::model::JobStatus::Deleted)
        );
        Ok(())
    });
}

#[test]
fn failed_local_play_preparation_leaves_no_environment_and_keeps_its_reason() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.failing.borrow_mut().insert("start".into());
        let f = Host::start_local_play(engine).await?;
        let play = json!({"problemId":"alpha"});
        let created = f
            .admin("POST", "/host/local-play", Some(play.clone()))
            .await?;
        let id = created.body["eventId"].as_str().expect("event id");
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let event = f.store.event(id)?;
        assert_eq!(event.status, tenkacloud_core::model::EventStatus::Archived);
        assert_eq!(event.schedule_error.unwrap().operation, "play_prepare");
        let attempt = f.admin("GET", "/host/local-play", None).await?.body["attempts"][0].clone();
        assert_eq!(attempt["phase"], "failed");
        assert!(
            attempt["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("start failed"))
        );
        assert!(f.store.event_jobs(id)?.iter().all(|job| job.status
            == tenkacloud_core::model::JobStatus::Deleted
            && job.unit.is_none()));
        f.engine.failing.borrow_mut().clear();
        assert_eq!(
            f.admin("POST", "/host/local-play", Some(play))
                .await?
                .status,
            201
        );
        Ok(())
    });
}

#[test]
fn ending_while_preparation_is_queued_never_opens_the_challenge_again() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().unwrap();
        f.host.local_play_tick()?;
        assert_eq!(
            f.admin("POST", &format!("/events/{id}/local-play/end"), None)
                .await?
                .status,
            202
        );
        f.host.drain().await?;
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let record = f.store.event(id)?;
        assert_eq!(record.status, tenkacloud_core::model::EventStatus::Archived);
        assert!(record.starts_at.is_none());
        assert!(
            f.store
                .event_jobs(id)?
                .iter()
                .all(|job| job.status == tenkacloud_core::model::JobStatus::Deleted)
        );
        Ok(())
    });
}

#[test]
fn overdue_local_play_is_removed_on_the_first_tick_after_a_pause() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().expect("event id");
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        // No browser, no scheduler ticks until the host comes back.
        f.advance(31 * 60_000);
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Archived
        );
        let listed = f.admin("GET", "/host/local-play", None).await?.body;
        assert_eq!(listed["attempts"][0]["phase"], "ended");
        assert_eq!(listed["attempts"][0]["active"], false);
        Ok(())
    });
}

#[test]
fn cleanup_failure_stays_visible_and_retry_removes_the_same_lab() {
    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let created = f
            .admin(
                "POST",
                "/host/local-play",
                Some(json!({"problemId":"alpha"})),
            )
            .await?;
        let id = created.body["eventId"].as_str().expect("event id");
        f.host.local_play_tick()?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let end = format!("/events/{id}/local-play/end");
        f.engine.failing.borrow_mut().insert("stop".into());
        f.admin("POST", &end, None).await?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        let listed = f.admin("GET", "/host/local-play", None).await?.body;
        assert_eq!(listed["attempts"][0]["phase"], "cleanup_failed");
        assert_eq!(listed["attempts"][0]["active"], true);
        f.engine.failing.borrow_mut().clear();
        f.admin("POST", &end, None).await?;
        f.host.drain().await?;
        f.host.local_play_tick()?;
        assert_eq!(
            f.store.event(id)?.status,
            tenkacloud_core::model::EventStatus::Archived
        );
        Ok(())
    });
}

#[test]
fn a_reload_checks_the_last_gateway_slot_before_replacing_the_catalog() {
    use tenkacloud_core::domain::{HostSettings, LocalCatalog};
    use tenkacloud_core::ports::PortRange;

    run(async {
        let engine = FakeEngine::with(&[]);
        let f = Host::serve_with_settings(
            engine.clone(),
            engine,
            Rc::new(LocalDatabase::memory()?),
            TestPlatform::start(),
            HostSettings {
                local_play: true,
                gateway_ports: Some(PortRange::parse_gateway("58080-58119")?),
                ..HostSettings::new(support::MASTER_KEY)
            },
        )
        .await?;
        let previous = || -> Result<LocalCatalog> {
            Ok(LocalCatalog {
                omitted: vec![serde_json::from_value(json!({
                    "problemId": "previous", "lacks": "docker", "reason": "Docker unavailable"
                }))?],
                ..LocalCatalog::default()
            })
        };
        f.host.publish_catalog(previous()?)?;
        f.host.assert_gateway_range()?;
        let before = f.admin("GET", "/host/catalog", None).await?.body;
        let candidate = LocalCatalog {
            items: Rc::new(vec![docker_problem("added")]),
            ..LocalCatalog::default()
        };
        let error = f
            .host
            .publish_catalog(candidate)
            .expect_err("slot 40 overlaps");
        assert!(
            error
                .to_string()
                .contains("58080 that added publishes for runtime slot 40")
        );
        let mut after = f.admin("GET", "/host/catalog", None).await?.body;
        assert_eq!(after["registrationErrors"][0], error.to_string());
        after
            .as_object_mut()
            .expect("catalog")
            .remove("registrationErrors");
        assert_eq!(after, before);
        f.host.assert_gateway_range()?;
        f.host.publish_catalog(previous()?)?;
        assert_eq!(f.admin("GET", "/host/catalog", None).await?.body, before);
        Ok(())
    });
}

#[test]
fn only_the_local_organizer_can_manage_installed_sources() {
    use tenkacloud_core::domain::{HostSettings, LocalCatalog};
    use tenkacloud_core::sources::{Addition, CatalogSources, Change};
    struct Records(Rc<Cell<usize>>);
    #[async_trait::async_trait(?Send)]
    impl CatalogSources for Records {
        async fn change(&self, change: Change) -> Result<()> {
            match change {
                Change::Add(Addition::Folder {
                    path,
                    allow_code: None,
                }) => assert_eq!(path, "/pack"),
                Change::Remove(id) | Change::Reload(id, None) => assert_eq!(id, "added"),
                _ => panic!("unexpected request"),
            }
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }
    run(async {
        let root = "/host/catalog/sources";
        let calls = Rc::new(Cell::new(0));
        for hostname in ["0.0.0.0", "127.0.0.1"] {
            let engine = FakeEngine::with(&[]);
            let f = Host::serve_with_settings(
                engine.clone(),
                engine,
                Rc::new(LocalDatabase::memory()?),
                TestPlatform::start(),
                HostSettings {
                    local_play: true,
                    gateway_hostname: hostname.into(),
                    ..HostSettings::new(support::MASTER_KEY)
                },
            )
            .await?;
            assert_eq!(refusal(f.admin("GET", root, None).await).0, 403);
            f.host.install_sources(Records(calls.clone()));
            f.host.publish_catalog(LocalCatalog::default())?;
            for (method, endpoint, body) in [
                ("GET", root, None),
                ("POST", root, Some(json!({"path":"/pack"}))),
                ("POST", "/host/catalog/sources/added/reload", None),
                ("DELETE", "/host/catalog/sources/added", None),
            ] {
                let response = f.admin(method, endpoint, body).await;
                if hostname == "127.0.0.1" {
                    let answer = response?;
                    if method == "GET" {
                        assert_eq!(answer.body["canAdd"], true);
                    }
                } else {
                    assert_eq!(refusal(response).0, 403);
                    assert_eq!(calls.get(), 0);
                }
            }
        }
        assert_eq!(calls.get(), 3);
        Ok(())
    })
}

#[test]
fn event_work_and_reads_continue_during_a_source_change() {
    use tenkacloud_core::domain::LocalCatalog;
    use tenkacloud_core::sources::{CatalogSources, Change};
    use tokio::sync::Notify;
    struct Paused {
        started: Rc<Notify>,
        finish: Rc<Notify>,
    }
    #[async_trait::async_trait(?Send)]
    impl CatalogSources for Paused {
        async fn change(&self, _: Change) -> Result<()> {
            self.started.notify_one();
            self.finish.notified().await;
            Ok(())
        }
    }

    run(async {
        let f = Host::start_local_play(FakeEngine::with(&["alpha"])).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        let started = Rc::new(Notify::new());
        let finish = Rc::new(Notify::new());
        f.host.install_sources(Paused {
            started: started.clone(),
            finish: finish.clone(),
        });
        f.host.publish_catalog(LocalCatalog {
            sources: vec![json!({"id":"original"})],
            ..Default::default()
        })?;
        let path = "/host/catalog/sources";
        let add = f.admin("POST", path, Some(json!({"path":"/fixture"})));
        let play = async {
            started.notified().await;
            let sources = f.admin("GET", path, None).await?;
            assert_eq!(sources.body["sources"][0]["id"], "original");
            f.start_event(&id).await?;
            assert_eq!(
                f.admin("GET", &format!("/events/{id}"), None).await?.status,
                200
            );
            assert_eq!(
                f.play(&teams[0], "GET", "/portal/me", None).await?.status,
                200
            );
            finish.notify_one();
            Ok(())
        };
        let (response, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::try_join!(add, play)
        })
        .await
        .expect("the event must progress before acquisition completes")?;
        assert_eq!(response.body["updated"], true);
        Ok(())
    });
}
