//! The coordination Battle boundary. Game rules stay in the pinned catalog plugin; the host owns
//! its state, clock, roster and scores.

use serde_json::{Map, Value};

use crate::error::Result;

/// One loaded plugin. Every call is a synchronous, pure transition over JSON state.
pub trait HostPlugin {
    fn state_schema_version(&self) -> i64;
    /// Whether the plugin declares both `tickOnRequest` and `tick`.
    fn ticks_on_request(&self) -> bool;
    fn initial_state(&self, context: &Value) -> Result<Value>;
    /// `timing` is absent while no end is scheduled.
    fn tick(&self, state: &Value, elapsed_ms: i64, timing: Option<&Value>) -> Result<Value>;
    /// `Ok(Err(reason))` is the plugin's public rejection of this operation.
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>>;
    fn project_for_team(&self, state: &Value, team_id: &str) -> Result<Value>;
    /// `None` when the plugin keeps no scores.
    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>>;
    /// `Ok(None)` when the plugin declares no migration.
    fn migrate_state(&self, state: &Value, from_version: i64) -> Result<Option<Value>>;
}
