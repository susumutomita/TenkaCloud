//! What a Battle is told about time, when its state is written, and which state it can go on with.

mod support;

use std::rc::Rc;

use serde_json::{Map, Value, json};
use support::{Entrant, Host, START, TestPlatform, refusal, run};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::coordination::{LocalMatch, MatchClock, transition};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::iso;
use tenkacloud_sqlite::LocalDatabase;

const DUEL: &str = "sample-duel";
const MINUTE: i64 = 60_000;

/// Shows what it was told at its creation and at its last tick. Every move earns one point.
struct Witness {
    version: i64,
    migrates: Option<bool>,
}

const CURRENT: Witness = Witness {
    version: 1,
    migrates: None,
};

impl HostPlugin for Witness {
    fn state_schema_version(&self) -> i64 {
        self.version
    }
    fn ticks_on_request(&self) -> bool {
        true
    }
    fn initial_state(&self, context: &Value) -> Result<Value> {
        let teams = context["teamIds"].as_array().into_iter().flatten();
        let scores: Map<String, Value> = teams
            .filter_map(|team| Some((team.as_str()?.to_owned(), 0.into())))
            .collect();
        Ok(json!({ "created": context["matchDurationMs"], "scores": scores }))
    }
    fn tick(&self, state: &Value, elapsed_ms: i64, timing: Option<&Value>) -> Result<Value> {
        let mut state = state.clone();
        state["at"] = elapsed_ms.into();
        state["lasts"] = timing.map_or(Value::Null, |timing| timing["matchDurationMs"].clone());
        Ok(state)
    }
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        _operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let mut state = state.clone();
        let points = state["scores"][team_id].as_i64().unwrap_or(0);
        state["scores"][team_id] = (points + 1).into();
        Ok(Ok(state))
    }
    fn project_for_team(&self, state: &Value, _team_id: &str) -> Result<Value> {
        Ok(json!([state["created"], state["at"], state["lasts"]]))
    }
    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>> {
        Ok(state["scores"].as_object().cloned())
    }
    fn migrate_state(&self, state: &Value, from_version: i64) -> Result<Option<Value>> {
        let mut state = state.clone();
        state["from"] = from_version.into();
        match self.migrates {
            None => Ok(None),
            Some(true) => Ok(Some(state)),
            Some(false) => fail!("It cannot be read."),
        }
    }
}

struct Match {
    host: Host,
    event: String,
    teams: Vec<Entrant>,
}

impl Match {
    async fn begin(database: &Rc<LocalDatabase>, schedule: Value) -> Result<Self> {
        let platform = TestPlatform::start();
        let host = Host::with_battle(DUEL, Rc::new(CURRENT), database, &platform).await?;
        let (event, teams) = host.create(&[DUEL], &["red", "blue"]).await?;
        host.deploy(&event).await?;
        let begun = Self { host, event, teams };
        begun.ask("PATCH", "/schedule", schedule).await?;
        Ok(begun)
    }
    async fn ask(&self, method: &str, path: &str, body: Value) -> Result<()> {
        let path = format!("/events/{}{path}", self.event);
        self.host.admin(method, &path, Some(body)).await?;
        self.host.host.drain().await
    }
    /// The length it was created with, its time, and its length now.
    async fn look(&self) -> Result<Value> {
        let path = "/portal/me/coordination/projection";
        let answer = self.host.play(&self.teams[0], "GET", path, None).await?;
        Ok(answer.body["projection"].clone())
    }
    async fn play(&self) -> Result<()> {
        let body = json!({ "op": {} });
        let path = "/portal/me/coordination/op";
        let team = &self.teams[0];
        self.host.play(team, "POST", path, Some(body)).await?;
        Ok(())
    }
    /// The time that the stored match shows.
    fn saved(&self) -> Result<Value> {
        let row = self.host.store.coordination(&self.event, DUEL)?;
        let row: Value = serde_json::from_str(&row.unwrap_or_default())?;
        Ok(row["state"]["at"].clone())
    }
}

#[test]
fn a_battle_knows_how_long_it_lasts_without_the_pauses() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let ten = json!({ "startNow": true, "durationMinutes": 10 });
        let game = Match::begin(&database, ten).await?;
        game.host.advance(MINUTE);
        let created = 10 * MINUTE;
        assert_eq!(game.look().await?, json!([created, MINUTE, 10 * MINUTE]));
        let longer = json!({ "endsAt": iso(START + 20 * MINUTE) });
        game.ask("PATCH", "/schedule", longer).await?;
        game.host.advance(MINUTE);
        assert_eq!(
            game.look().await?,
            json!([created, 2 * MINUTE, 20 * MINUTE])
        );
        game.ask("POST", "/lock-scoring", json!({})).await?;
        game.host.advance(3 * MINUTE);
        game.ask("DELETE", "/lock-scoring", json!({})).await?;
        game.host.advance(MINUTE);
        assert_eq!(
            game.look().await?,
            json!([created, 3 * MINUTE, 17 * MINUTE])
        );

        // Without an end nobody can say it, until there is one.
        let database = Rc::new(LocalDatabase::memory()?);
        let game = Match::begin(&database, json!({ "startNow": true })).await?;
        game.host.advance(MINUTE);
        assert_eq!(game.look().await?, json!([null, MINUTE, null]));
        let end = json!({ "endsAt": iso(START + 30 * MINUTE) });
        game.ask("PATCH", "/schedule", end).await?;
        assert_eq!(game.look().await?, json!([null, MINUTE, 30 * MINUTE]));
        Ok(())
    });
}

#[test]
fn looking_on_is_written_from_time_to_time_and_what_counts_at_once() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let game = Match::begin(&database, json!({ "startNow": true })).await?;
        game.host.advance(5_000);
        game.look().await?;
        assert_eq!(game.saved()?, 5_000);
        game.host.advance(4_999);
        assert_eq!(game.look().await?[1], 9_999);
        assert_eq!(game.saved()?, 5_000);
        game.host.advance(1);
        game.look().await?;
        assert_eq!(game.saved()?, 10_000);
        // A point is never only in memory.
        game.host.advance(1_000);
        game.play().await?;
        assert_eq!(game.saved()?, 11_000);
        assert_eq!(game.host.store.team(&game.teams[0].team_id)?.score.0, 1.0);

        // The clock stands still while the scoring is locked.
        for (method, path, before, saved) in [
            ("POST", "/lock-scoring", 11_000, 13_000),
            ("DELETE", "/lock-scoring", 13_000, 13_000),
            ("POST", "/end", 13_000, 15_000),
        ] {
            game.host.advance(1_000);
            game.look().await?;
            assert_eq!(game.saved()?, before, "{method} {path}");
            game.host.advance(1_000);
            game.ask(method, path, json!({})).await?;
            assert_eq!(game.saved()?, saved, "{method} {path}");
        }

        // A host that ends in order loses nothing that anybody saw.
        let game = Match::begin(&database, json!({ "startNow": true })).await?;
        game.host.advance(5_000);
        game.look().await?;
        game.host.advance(1_000);
        let shown = game.look().await?;
        assert_eq!(game.saved()?, 5_000);
        game.host.host.flush_matches()?;
        assert_eq!(game.saved()?, 6_000);
        let Match { host, event, teams } = game;
        host.host.drain().await?;
        let host = Host::with_battle(DUEL, Rc::new(CURRENT), &database, &host.platform).await?;
        let game = Match { host, event, teams };
        assert_eq!(game.look().await?, shown);
        Ok(())
    });
}

#[test]
fn a_battle_ends_when_the_host_says_and_stays_as_it_ended() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let game = Match::begin(&database, json!({ "startNow": true })).await?;
        let (host, event) = (&game.host, &game.event);
        host.advance(1_000);
        game.play().await?;
        let archive = format!("/events/{event}/archive");
        assert_eq!(refusal(host.admin("POST", &archive, None).await).0, 409);
        // A page whose clock is behind cannot take back what was played meanwhile.
        let schedule = format!("/events/{event}/schedule");
        let past = json!({ "endsAt": iso(START + 999) });
        assert_eq!(
            refusal(host.admin("PATCH", &schedule, Some(past)).await).0,
            409
        );
        let end = START + MINUTE;
        game.ask("PATCH", "/schedule", json!({ "endsAt": iso(end) }))
            .await?;
        host.advance(2 * MINUTE);
        let ended = json!({ "endsAt": iso(end), "updatedDeployments": 2 });
        let kept = || -> Result<Value> {
            let row = host.store.coordination(event, DUEL)?.unwrap_or_default();
            Ok(serde_json::from_str::<Value>(&row)?["state"].clone())
        };
        let mut last = None;
        for _ in 0..2 {
            let answer = host
                .admin("POST", &format!("/events/{event}/end"), None)
                .await?;
            assert_eq!(answer.body, ended);
            assert_eq!(game.saved()?, MINUTE);
            assert_eq!(*last.get_or_insert(kept()?), kept()?);
            host.advance(MINUTE);
        }
        let body = Some(json!({ "op": {} }));
        let path = "/portal/me/coordination/op";
        let late = refusal(host.play(&game.teams[0], "POST", path, body).await);
        assert_eq!((late.0, &*late.1), (422, "event_ended"));
        assert_eq!(game.look().await?[1], MINUTE);
        assert_eq!(host.store.team(&game.teams[0].team_id)?.score.0, 1.0);

        // It owns nothing outside the database, so nothing has to be torn down before.
        host.admin("POST", &archive, None).await?;
        assert_eq!(Some(kept()?), last);
        let jobs = host.store.event_jobs(event)?;
        assert!(jobs.iter().all(|job| job.unit.is_some()));
        Ok(())
    });
}

#[test]
fn a_match_of_another_version_goes_on_only_if_its_battle_can_read_it() -> Result<()> {
    let kept = |version: Option<i64>| LocalMatch {
        state: json!({ "scores": { "red": 3 } }),
        state_schema_version: version,
        match_secret: "secret".to_owned(),
        version: 7,
        scores: json!({ "red": 3 }).as_object().cloned().unwrap_or_default(),
        ticked_at: None,
    };
    let go_on = |version: i64, migrates: Option<bool>, stored: Option<i64>| {
        let plugin = Witness { version, migrates };
        let clock = MatchClock {
            elapsed_ms: 1_000,
            duration_ms: None,
        };
        transition(&plugin, &kept(stored), &["red".to_owned()], &clock, None)
    };
    // What says nothing is of the first version, and an equal one is taken as it is.
    for stored in [None, Some(1)] {
        let next = go_on(1, Some(false), stored)?.next;
        assert_eq!((next.version, next.state_schema_version), (8, Some(1)));
        assert_eq!(next.state["from"], Value::Null);
    }
    let next = go_on(3, Some(true), Some(2))?.next;
    assert_eq!(
        (next.state["from"].clone(), next.state_schema_version),
        (2.into(), Some(3))
    );
    assert_eq!(go_on(2, Some(true), None)?.next.state["from"], 1);
    for (version, migrates, stored, reason) in [
        (1, Some(true), Some(2), "newer_row"),
        (2, None, None, "missing_migration"),
        (2, Some(false), Some(1), "migration_failed"),
    ] {
        let refused = go_on(version, migrates, stored).err();
        let refused = refused.map(|error| error.to_string()).unwrap_or_default();
        assert!(refused.ends_with(reason), "{refused}");
    }
    Ok(())
}

#[test]
fn empty_teams_are_not_opponents_or_ranked() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let platform = TestPlatform::start();
        let h = Host::with_battle(DUEL, Rc::new(CURRENT), &database, &platform).await?;
        let slugs = (0..40).map(|i| format!("t-{i}")).collect::<Vec<_>>();
        let (event, teams) = h
            .create(
                &[DUEL],
                &slugs.iter().map(String::as_str).collect::<Vec<_>>(),
            )
            .await?;
        h.deploy(&event).await?;
        let path = format!("/events/{event}/entrance");
        let open = json!({"action":"open","mode":"roster","roster":(0..40).map(|i|format!("Person {i}\tTeam {i}")).collect::<Vec<_>>().join("\n")});
        let door = h.admin("POST", &path, Some(open)).await?.body;
        assert_eq!(door["shared"], true);
        assert!(door["reservedEnd"].is_null());
        for i in 0..27 {
            let data = json!({"name":format!("Person {i}"),"ticket":door["link"],"clientId":format!("{i:032}")});
            let ask = support::request("POST", "/portal/entrance", "", Some(data));
            assert_eq!(h.host.participant(ask).await?.status, 200);
        }
        assert!(
            h.admin(
                "POST",
                &path,
                Some(json!({"action":"start","confirmEmpty":true,"durationMinutes":4}))
            )
            .await
            .is_err()
        );
        assert!(h.store.event(&event)?.starts().is_none());
        assert!(
            h.store
                .teams(&event)?
                .iter()
                .all(|team| team.extra.get("absent").is_none())
        );
        h.admin(
            "POST",
            &path,
            Some(json!({"action":"start","confirmEmpty":true,"durationMinutes":10})),
        )
        .await?;
        let scheduled = h.store.event(&event)?;
        assert_eq!(
            scheduled.ends(),
            scheduled.starts().map(|start| start + 600_000)
        );
        h.play(&teams[0], "GET", "/portal/me/coordination/projection", None)
            .await?;
        h.host.flush_matches()?;
        let state: Value =
            serde_json::from_str(&h.store.coordination(&event, DUEL)?.expect("created"))?;
        let scores = state["state"]["scores"].as_object().expect("match");
        assert_eq!(scores.len(), 27);
        assert!(!scores.contains_key(&teams[27].team_id));
        let board = h
            .play(&teams[0], "GET", "/portal/leaderboard", None)
            .await?;
        assert_eq!(board.body["entries"].as_array().expect("board").len(), 27);
        assert_eq!(h.store.teams(&event)?.len(), 40);
        assert!(h.play(&teams[27], "GET", "/portal/me", None).await.is_err());
        Ok(())
    })
}
