//! Pinned bundles as the host's Battle plugins.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::pinned::Definition;

use crate::engine::{Arg, Contract, Failure, Instance, Limits};

/// Loads each pinned bundle once, after checking its digest.
#[derive(Default)]
pub struct BundleLoader {
    limits: Limits,
    /// By the digest of the definition that pins the bundle.
    plugins: RefCell<HashMap<String, Rc<BundlePlugin>>>,
}

impl BundleLoader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(limits: Limits) -> Self {
        Self {
            limits,
            plugins: RefCell::default(),
        }
    }
}

impl PluginLoader for BundleLoader {
    fn load(&self, definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        if let Some(plugin) = self.plugins.borrow().get(definition.digest()) {
            return Ok(Rc::clone(plugin) as Rc<dyn HostPlugin>);
        }
        #[derive(Deserialize)]
        struct Pinned {
            kind: String,
            bundle: String,
            digest: String,
        }
        let Ok(pinned) = serde_json::from_str::<Pinned>(definition) else {
            fail!("Invalid pinned coordination bundle.");
        };
        let coordinates = matches!(&*pinned.kind, "coordination" | "cloudformation");
        if !coordinates || sha256_hex(&pinned.bundle) != pinned.digest {
            fail!("Invalid pinned coordination bundle.");
        }
        let instance = Instance::load(&pinned.bundle, self.limits).map_err(|error| error.fault)?;
        let plugin = Rc::new(BundlePlugin {
            bundle: pinned.bundle,
            limits: self.limits,
            contract: instance.contract,
            instance: RefCell::new(Some(instance)),
        });
        self.plugins
            .borrow_mut()
            .insert(definition.digest().to_owned(), Rc::clone(&plugin));
        Ok(plugin)
    }
}

struct BundlePlugin {
    bundle: String,
    limits: Limits,
    contract: Contract,
    /// Empty after a call that left the engine in an unknown state.
    instance: RefCell<Option<Instance>>,
}

impl BundlePlugin {
    fn call(&self, hook: &str, arguments: &[Arg<'_>]) -> Result<Option<Value>> {
        let mut slot = self.instance.borrow_mut();
        let instance = match slot.take() {
            Some(instance) => instance,
            None => Instance::load(&self.bundle, self.limits).map_err(|error| error.fault)?,
        };
        let result = instance.call(hook, arguments);
        if !matches!(result, Err(Failure { broken: true, .. })) {
            *slot = Some(instance);
        }
        result.map_err(|error| error.fault)
    }

    /// A hook whose JSON result the host stores or sends.
    fn answer(&self, hook: &str, arguments: &[Arg<'_>]) -> Result<Value> {
        match self.call(hook, arguments)? {
            Some(value) => Ok(value),
            None => fail!("Coordination plugin returned nothing from {hook}."),
        }
    }
}

impl HostPlugin for BundlePlugin {
    fn state_schema_version(&self) -> i64 {
        self.contract.version
    }

    fn ticks_on_request(&self) -> bool {
        self.contract.ticks
    }

    fn initial_state(&self, context: &Value) -> Result<Value> {
        self.answer("initialState", &[Arg::Json(context)])
    }

    fn tick(&self, state: &Value, elapsed_ms: i64, timing: Option<&Value>) -> Result<Value> {
        let timing = timing.map_or(Arg::Undefined, Arg::Json);
        self.answer("tick", &[Arg::Json(state), Arg::Number(elapsed_ms), timing])
    }

    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let arguments = [Arg::Json(state), Arg::Text(team_id), Arg::Json(operation)];
        let mut answer = self.answer("dispatch", &arguments)?;
        if let Some(reason) = answer["rejection"].as_str() {
            return Ok(Err(reason.to_owned()));
        }
        match answer.get_mut("state") {
            Some(state) => Ok(Ok(state.take())),
            None => fail!("Coordination plugin returned nothing from applyOp."),
        }
    }

    fn project_for_team(&self, state: &Value, team_id: &str) -> Result<Value> {
        self.answer("projectForTeam", &[Arg::Json(state), Arg::Text(team_id)])
    }

    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>> {
        match self.call("teamScores", &[Arg::Json(state)])? {
            None => Ok(None),
            Some(Value::Object(scores)) => Ok(Some(scores)),
            Some(_) => fail!("Plugin returned an invalid score."),
        }
    }

    fn migrate_state(&self, state: &Value, from_version: i64) -> Result<Option<Value>> {
        if !self.contract.migrates {
            return Ok(None);
        }
        let arguments = [Arg::Json(state), Arg::Number(from_version)];
        self.answer("migrateState", &arguments).map(Some)
    }
}
