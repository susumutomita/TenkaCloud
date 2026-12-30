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
