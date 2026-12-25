//! An organizer starts the Battle of an event over.

mod support;

use std::rc::Rc;

use serde_json::{Map, Value, json};
use support::{Entrant, FakeEngine, Host, TestPlatform, refusal, run};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{Problem, Runtime};
use tenkacloud_core::params;
use tenkacloud_core::pinned::Definition;
use tenkacloud_sqlite::LocalDatabase;

const DUEL: &str = "crypto-battle";

/// Every move adds its points to the team that made it. Its state shows when it was ticked, and as
/// in a real game its clock never runs backwards. No points at all break it.
struct Tally;

impl HostPlugin for Tally {
    fn state_schema_version(&self) -> i64 {
        1
    }
    fn ticks_on_request(&self) -> bool {
        true
    }
    fn initial_state(&self, context: &Value) -> Result<Value> {
        let teams = context["teamIds"].as_array().into_iter().flatten();
        let scores: Map<String, Value> = teams
            .filter_map(|team| Some((team.as_str()?.to_owned(), 0.into())))
            .collect();
        Ok(json!({ "scores": scores, "at": null, "secret": context["matchSecret"] }))
    }
    fn tick(&self, state: &Value, elapsed_ms: i64, _timing: Option<&Value>) -> Result<Value> {
        if state["broken"] == true {
            fail!("The game is broken.");
        }
        let mut state = state.clone();
        state["at"] = elapsed_ms.max(state["at"].as_i64().unwrap_or(0)).into();
        Ok(state)
    }
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let mut state = state.clone();
        state["broken"] = operation["points"].is_null().into();
        let points = state["scores"][team_id].as_i64().unwrap_or(0);
        state["scores"][team_id] = (points + operation["points"].as_i64().unwrap_or(0)).into();
        Ok(Ok(state))
    }
    fn project_for_team(&self, state: &Value, _team_id: &str) -> Result<Value> {
        Ok(state.clone())
    }
    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>> {
        Ok(state["scores"].as_object().cloned())
    }
    fn migrate_state(&self, _state: &Value, _from_version: i64) -> Result<Option<Value>> {
        Ok(None)
    }
}

struct Plugins;

impl PluginLoader for Plugins {
    fn load(&self, _definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        Ok(Rc::new(Tally))
    }
}

/// A process that offers the Battle and the container exercise `alpha`.
async fn serve(database: &Rc<LocalDatabase>, platform: &Rc<TestPlatform>) -> Result<Host> {
    let definition = json!({ "kind": "coordination", "metadata": {} }).to_string();
    let duel = json!({ "problemId": DUEL, "name": "Duel", "definition": definition });
    let duel = Problem {
        runtime: Some(Runtime::Coordination),
        ..serde_json::from_value(duel)?
    };
    let docker = FakeEngine::with(&["alpha"]);
    let engine = CompetitionEngine::new(CompetitionParts {
        docker: Rc::clone(&docker) as _,
        offers_docker: true,
        cloud: None,
        clouds: None,
        applications: None,
        battles: vec![duel],
        plugins: Rc::new(Plugins),
        submissions: Vec::new(),
        warnings: Vec::new(),
    })?;
    let database = Rc::clone(database) as Rc<dyn SqlDatabase>;
    Host::serve(Rc::new(engine), docker, database, Rc::clone(platform)).await
}

async fn over(host: &Host, event: &str, problem: &str) -> Result<Value> {
    let path = format!("/events/{event}/problems/{problem}/coordination/reset");
    Ok(host.admin("POST", &path, None).await?.body)
}

async fn earn(host: &Host, team: &Entrant, points: i64, run: Option<&str>) -> Result<Value> {
    let mut body = json!({ "op": { "points": points } });
    if let Some(run) = run {
        body["runId"] = run.into();
    }
    let path = "/portal/me/coordination/op";
    let answer = host.play(team, "POST", path, Some(body)).await?;
    Ok(answer.body["projection"].clone())
}

async fn look(host: &Host, team: &Entrant) -> Result<Value> {
    let path = "/portal/me/coordination/projection";
    Ok(host.play(team, "GET", path, None).await?.body["projection"].clone())
}

/// The run that the portal pins its moves to, and the points of the team.
async fn shown(host: &Host, team: &Entrant) -> Result<(Value, Value)> {
    let view = host.play(team, "GET", "/portal/me", None).await?.body;
    let mut problems = view["problems"].as_array().into_iter().flatten();
    let duel = problems.find(|problem| problem["problemId"] == DUEL);
    let duel = duel.cloned().unwrap_or_default();
    Ok((duel["coordinationRunId"].clone(), duel["score"].clone()))
}

/// The rows of the event's matches.
fn kept(database: &LocalDatabase, event: &str) -> Result<Vec<(String, Value)>> {
    let sql = "SELECT problem_id,body FROM host_coordination WHERE event_id=? ORDER BY rowid";
    let rows = database.query(sql, params![event])?;
    rows.iter()
        .map(|row| {
            Ok((
                text(row, 0)?.to_owned(),
                serde_json::from_str(text(row, 1)?)?,
            ))
        })
        .collect()
}

#[test]
fn a_battle_starts_over_and_keeps_the_match_that_ended() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let platform = TestPlatform::start();
        let host = serve(&database, &platform).await?;
        let (event, teams) = host.create(&[DUEL, "alpha"], &["red", "blue"]).await?;
        // There is no match before the environments exist.
        let missing = |problem| {
            let answer = over(&host, &event, problem);
            async { refusal(answer.await.map(tenkacloud_core::api::ApiResponse::ok)) }
        };
        assert_eq!(missing(DUEL).await.0, 404);
        host.deploy(&event).await?;
        host.start_event(&event).await?;
        host.advance(60_000);
        earn(&host, &teams[0], 40, None).await?;
        earn(&host, &teams[1], 15, None).await?;
        let first = look(&host, &teams[0]).await?;
        assert_eq!(shown(&host, &teams[0]).await?, (Value::Null, 40.into()));
        // Only the Battle can start over.
        assert_eq!(missing("alpha").await.0, 404);
        assert_eq!(missing("another").await.0, 404);

        host.advance(60_000);
        let started = over(&host, &event, DUEL).await?;
        let run = started["runId"].as_str().unwrap_or_default().to_owned();
        assert_eq!(
            started,
            json!({
                "eventId": event, "problemId": DUEL, "runId": run, "previousRunId": "default",
            })
        );
        for team in &teams {
            let (current, score) = shown(&host, team).await?;
            assert_eq!((current, score), (run.clone().into(), 0.into()));
        }
        let fresh = look(&host, &teams[0]).await?;
        assert_ne!(fresh["secret"], first["secret"]);
        assert_eq!(fresh["at"], 120_000);
        // A page that still shows the match that ended cannot move in the new one.
        let job = host.store.job_id(&event, &teams[0].team_id, DUEL)?;
        for old in ["default", job.as_deref().unwrap_or_default()] {
            let moved = earn(&host, &teams[0], 7, Some(old)).await;
            let refused = refusal(moved.map(tenkacloud_core::api::ApiResponse::ok));
            let changed = "coordination_run_changed".to_owned();
            assert_eq!(refused, (409, changed.clone(), changed));
        }
        earn(&host, &teams[0], 7, Some(&run)).await?;
        let rows = kept(&database, &event)?;
        let names: Vec<&str> = rows.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, [DUEL, "crypto-battle#default"]);
        assert_eq!(rows[1].1["state"]["scores"][&teams[0].team_id], 40);
        assert_eq!(rows[1].1["matchSecret"], first["secret"]);

        // A new process goes on with the match that is current.
        host.host.flush_matches()?;
        host.host.drain().await?;
        let host = serve(&database, &platform).await?;
        assert_eq!(
            shown(&host, &teams[0]).await?,
            (run.clone().into(), 7.into())
        );
        assert_eq!(look(&host, &teams[0]).await?["secret"], fresh["secret"]);
        // Two matches are kept beside the current one.
        for _ in 0..2 {
            let previous = shown(&host, &teams[0]).await?.0;
            assert_eq!(over(&host, &event, DUEL).await?["previousRunId"], previous);
        }
        let rows = kept(&database, &event)?;
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|(name, _)| !name.ends_with("#default")));
        let points: f64 = {
            let team = host.store.team(&teams[0].team_id)?;
            team.score_events.iter().map(|entry| entry.points.0).sum()
        };
        assert_eq!(points, 0.0);

        host.admin("POST", &format!("/events/{event}/end"), None)
            .await?;
        let late = over(&host, &event, DUEL).await;
        let late = refusal(late.map(tenkacloud_core::api::ApiResponse::ok));
        assert_eq!((late.0, late.1.as_str()), (409, "event_ended"));
        Ok(())
    });
}

#[test]
fn a_battle_can_start_over_before_play_and_while_scoring_is_locked() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let host = serve(&database, &TestPlatform::start()).await?;
        let (event, teams) = host.create(&[DUEL], &["red", "blue"]).await?;
        host.deploy(&event).await?;
        // Long after the event was created, but nothing of the match has passed yet.
        host.advance(3_600_000);
        let first = over(&host, &event, DUEL).await?["runId"].clone();
        host.start_event(&event).await?;
        host.advance(60_000);
        earn(&host, &teams[1], 9, first.as_str()).await?;
        let lock = format!("/events/{event}/lock-scoring");
        host.admin("POST", &lock, None).await?;
        host.advance(60_000);
        let second = over(&host, &event, DUEL).await?;
        assert_eq!(second["previousRunId"], first);
        let run = second["runId"].clone();
        assert_eq!(shown(&host, &teams[1]).await?, (run.clone(), 0.into()));
        host.admin("DELETE", &lock, None).await?;
        host.advance(60_000);
        // The time of the lock is no part of the new match either.
        assert_eq!(look(&host, &teams[1]).await?["at"], 120_000);
        earn(&host, &teams[1], 4, run.as_str()).await?;
        assert_eq!(shown(&host, &teams[1]).await?, (run, 4.into()));
        Ok(())
    });
}

#[test]
fn a_battle_that_cannot_go_on_can_start_over() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let platform = TestPlatform::start();
        let host = serve(&database, &platform).await?;
        let (event, teams) = host.create(&[DUEL], &["red", "blue"]).await?;
        host.deploy(&event).await?;
        host.start_event(&event).await?;
        host.advance(60_000);
        earn(&host, &teams[0], 40, None).await?;
        let path = "/portal/me/coordination/op";
        let body = json!({ "op": { "points": null } });
        host.play(&teams[0], "POST", path, Some(body)).await?;
        host.advance(60_000);
        assert!(look(&host, &teams[0]).await.is_err());

        over(&host, &event, DUEL).await?;
        let told = platform.log.borrow().join("\n");
        assert!(told.contains("could not be brought up to date: The game is broken."));
        assert_eq!(look(&host, &teams[0]).await?["at"], 120_000);
        assert_eq!(shown(&host, &teams[0]).await?.1, 0);
        let rows = kept(&database, &event)?;
        assert_eq!(rows[1].1["state"]["scores"][&teams[0].team_id], 40);
        Ok(())
    });
}

#[test]
fn a_team_that_the_battle_is_closed_to_keeps_no_points_of_the_match_that_ended() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let host = serve(&database, &TestPlatform::start()).await?;
        let (event, teams) = host.create(&["alpha", DUEL], &["red", "blue"]).await?;
        host.deploy(&event).await?;
        host.start_event(&event).await?;
        host.advance(60_000);
        earn(&host, &teams[0], 40, None).await?;
        let flag = json!({ "key": "challengePrerequisiteGate", "enabled": true });
        host.admin("PUT", "/feature-flags", Some(flag)).await?;
        let gate = json!({
            "gateProblemId": "alpha", "unlockTargetIds": [DUEL], "defaultPolicy": "required",
            "completionBonus": 0,
        });
        let path = format!("/events/{event}/progression-gate");
        host.admin("PUT", &path, Some(gate)).await?;
        assert_eq!(host.store.team(&teams[0].team_id)?.score.0, 40.0);
        over(&host, &event, DUEL).await?;
        assert_eq!(host.store.team(&teams[0].team_id)?.score.0, 0.0);
        Ok(())
    });
}
