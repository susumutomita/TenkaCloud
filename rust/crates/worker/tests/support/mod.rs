//! The clock, the log and a small Battle, for the tests of a shared service.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use serde_json::{Map, Value, json};
use tenkacloud_battle::BundleLoader;
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Problem, Runtime};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tokio::time::Instant;

use crate::stage::START;

pub const DUEL: &str = "crypto-battle";

/// Time stands still unless every task waits for it.
pub struct Clock {
    zero: Instant,
    pub log: RefCell<Vec<String>>,
}

impl Clock {
    pub fn start() -> Rc<Self> {
        Rc::new(Self {
            zero: Instant::now(),
            log: RefCell::default(),
        })
    }
}

impl Platform for Clock {
    fn now(&self) -> i64 {
        START + i64::try_from(self.zero.elapsed().as_millis()).expect("time")
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).expect("random bytes");
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {
        panic!("a process of a shared service keeps no work of its own");
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        panic!("a shared service has no ports of its own");
    }
}

/// Counts moves; every tick is a move of nobody, so a lost or repeated one shows.
struct Counting;

impl HostPlugin for Counting {
    fn state_schema_version(&self) -> i64 {
        1
    }
    fn ticks_on_request(&self) -> bool {
        true
    }
    fn initial_state(&self, context: &Value) -> Result<Value> {
        Ok(
            json!({ "secret": context["matchSecret"], "ticks": [], "scores": {
            "teams": context["teamIds"],
        }, "moves": [] }),
        )
    }
    fn tick(&self, state: &Value, elapsed_ms: i64, _timing: Option<&Value>) -> Result<Value> {
        let mut state = state.clone();
        let ticks = state["ticks"].as_array_mut().expect("ticks");
        if ticks.last().and_then(Value::as_i64) != Some(elapsed_ms) {
            ticks.push(elapsed_ms.into());
        }
        Ok(state)
    }
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let mut state = state.clone();
        let moves = state["moves"].as_array_mut().expect("moves");
        let bulk = operation["bulk"].as_u64().unwrap_or(0);
        let bulk = "x".repeat(usize::try_from(bulk).expect("a length"));
        moves.push(json!([team_id, operation["n"], bulk]));
        Ok(Ok(state))
    }
    fn project_for_team(&self, state: &Value, _team_id: &str) -> Result<Value> {
        Ok(state.clone())
    }
    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>> {
        let moves = state["moves"].as_array().expect("moves");
        let teams = state["scores"]["teams"].as_array().expect("teams");
        let score = |team: &Value| moves.iter().filter(|each| each[0] == *team).count();
        let scores = teams.iter().map(|team| {
            let name = team.as_str().expect("team").to_owned();
            (name, score(team).into())
        });
        Ok(Some(scores.collect()))
    }
    fn migrate_state(&self, _state: &Value, _from_version: i64) -> Result<Option<Value>> {
        Ok(None)
    }
}

pub struct Plugins;

impl PluginLoader for Plugins {
    fn load(&self, definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        if definition.member("digest")?.is_string() {
            return BundleLoader::new().load(definition);
        }
        Ok(Rc::new(Counting))
    }
}

pub fn duel() -> Problem {
    let definition = json!({ "kind": "coordination", "metadata": {} });
    Problem {
        runtime: Some(Runtime::Coordination),
        ..serde_json::from_value(json!({
            "problemId": DUEL, "name": "Duel", "definition": definition.to_string(),
        }))
        .expect("problem")
    }
}
