//! Problems that run in clouds other than AWS, or in several clouds at once: what an event pins of
//! them, and what an environment records about each of its targets.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::cloud::{StackUnit, private_output_key};
use crate::error::Result;
use crate::fail;
use crate::js::{insert_some, iso};
use crate::model::{DefinitionKind, Job, definition_kind};
use crate::object;
use crate::pinned::Definition;

/// The provider whose targets are CloudFormation stacks, like the problems that run only there.
pub const AMAZON: &str = "aws";

/// One place that a problem is deployed to, as an event pins it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub provider: String,
    pub engine: String,
    /// The targets whose outputs or existence it needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// Parameters that take the output of another target.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub inputs: Map<String, Value>,
    /// Outputs that nobody is shown: the answers, and what the problem declares as secrets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive: Vec<String>,
    /// What the provider is given: for AWS the definition of a stack.
    pub body: Value,
}

/// An input, and the output that it takes.
struct Binding<'a> {
    parameter: &'a str,
    from: &'a str,
    output: &'a str,
}

impl Target {
    fn bindings(&self) -> impl Iterator<Item = Binding<'_>> {
        self.inputs.iter().map(|(parameter, binding)| Binding {
            parameter,
            from: binding["fromTarget"].as_str().unwrap_or_default(),
            output: binding["output"].as_str().unwrap_or_default(),
        })
    }
}

/// The targets of a pinned problem, in the order of the problem's author.
pub fn targets(definition: &Definition) -> Result<Vec<Target>> {
    let targets = Vec::<Target>::deserialize(definition.member("targets")?)?;
    if targets.is_empty() {
        fail!("A pinned problem names no place to run in.");
    }
    Ok(targets)
}

/// The providers a problem needs a connection to, each once.
pub fn providers(definition: &Definition) -> Result<Vec<String>> {
    match definition_kind(definition)? {
        DefinitionKind::Cloudformation => Ok(vec![AMAZON.to_owned()]),
        DefinitionKind::Cloud => Ok(distinct_providers(
            targets(definition)?
                .into_iter()
                .map(|target| target.provider),
        )),
        _ => Ok(Vec::new()),
    }
}

/// Keep the author's order for both pinned and not-yet-deployable targets.
pub fn distinct_providers(targets: impl Iterator<Item = String>) -> Vec<String> {
    let mut providers = Vec::new();
    for provider in targets {
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    providers
}

/// How many targets have to exist before each of them, by its id. The first ones have none.
fn waves(targets: &[Target]) -> HashMap<&str, usize> {
    let mut waves: HashMap<&str, usize> = HashMap::new();
    // A graph without a cycle is settled after as many rounds as it has targets.
    for _ in targets {
        for target in targets {
            let needed = target.depends_on.iter();
            let needed = needed.filter_map(|id| waves.get(id.as_str()));
            let wave = needed.max().map_or(0, |wave| wave + 1);
            waves.insert(&target.id, wave);
        }
    }
    waves
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TargetStatus {
    /// Nothing was asked of its provider.
    Pending,
    InProgress,
    Complete,
    Failed,
}

/// What an environment has at one target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deployed {
    pub id: String,
    pub provider: String,
    pub status: TargetStatus,
    /// When its provider was asked for it, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    pub updated_at: i64,
    /// Since when its provider has not answered, however many processes asked it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silent_since: Option<i64>,
    /// Where its provider keeps it. A connection to another place never answers for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Its name there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Map<String, Value>>,
    /// The unit of a CloudFormation stack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<Value>,
}

impl Deployed {
    pub fn planned(target: &Target, now: i64) -> Self {
        Self {
            id: target.id.clone(),
            provider: target.provider.clone(),
            status: TargetStatus::Pending,
            since: None,
            updated_at: now,
            silent_since: None,
            place: None,
            name: None,
            failure: None,
            outputs: None,
            stack: None,
        }
    }
    pub fn outputs(&self) -> Option<&Map<String, Value>> {
        match &self.stack {
            Some(stack) => stack.get("outputs")?.as_object(),
            None => self.outputs.as_ref(),
        }
    }
    pub fn output(&self, key: &str) -> Option<&str> {
        self.outputs()?.get(key)?.as_str()
    }
}

/// Recorded before the first request for any target, so that whatever exists can be removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudUnit {
    pub kind: String,
    pub targets: Vec<Deployed>,
}

impl CloudUnit {
    pub fn new(targets: &[Target], now: i64) -> Self {
        let planned = targets.iter().map(|target| Deployed::planned(target, now));
        Self {
            kind: "cloud".to_owned(),
            targets: planned.collect(),
        }
    }
    pub fn of(job: &Job) -> Result<Self> {
        let Some(unit) = &job.unit else {
            fail!("Job {} owns nothing in a cloud.", job.job_id)
        };
        Ok(serde_json::from_str(unit)?)
    }
    pub fn target(&self, id: &str) -> Option<&Deployed> {
        self.targets.iter().find(|target| target.id == id)
    }
    /// The parameters that `target` takes from others, or the first one that nobody returned.
    pub fn inputs(&self, target: &Target) -> Result<Vec<(String, String)>> {
        let values = target.bindings().map(|binding| {
            let value = self.target(binding.from);
            let Some(value) = value.and_then(|from| from.output(binding.output)) else {
                fail!("{} returned no {}.", binding.from, binding.output);
            };
            Ok((binding.parameter.to_owned(), value.to_owned()))
        });
        values.collect()
    }
}

/// What finished deployments returned, wherever they run.
#[derive(Debug, Clone, Default)]
pub struct Outputs {
    /// Those of a problem that runs in one place.
    own: Map<String, Value>,
    /// Those of each target, for a problem that also runs in other clouds than AWS.
    targets: Vec<(String, Map<String, Value>)>,
}

impl Outputs {
    pub fn of(job: &Job) -> Result<Self> {
        if job.kind()? != DefinitionKind::Cloud {
            let own = StackUnit::of(job)?.outputs.unwrap_or_default();
            return Ok(own.into());
        }
        let targets = CloudUnit::of(job)?.targets.into_iter();
        let outputs = targets.map(|target| {
            let outputs = target.outputs().cloned().unwrap_or_default();
            (target.id, outputs)
        });
        let targets: Vec<(String, Map<String, Value>)> = outputs.collect();
        let own = match targets.as_slice() {
            [(_, only)] => only.clone(),
            _ => Map::new(),
        };
        Ok(Self { own, targets })
    }
    pub fn output(&self, key: &str) -> Option<&str> {
        self.own.get(key)?.as_str()
    }
    pub fn at(&self, target: &str, key: &str) -> Option<&str> {
        let mut targets = self.targets.iter();
        let (_, outputs) = targets.find(|(id, _)| id == target)?;
        outputs.get(key)?.as_str()
    }
}

impl From<Map<String, Value>> for Outputs {
    fn from(own: Map<String, Value>) -> Self {
        Self {
            own,
            targets: Vec::new(),
        }
    }
}

/// By which organizers and participants name one target of an environment. It begins with the
/// target, and ends with what is random of the environment's own id.
pub fn target_deployment_id(job: &Job, target: &str) -> String {
    format!("{target}-{}", job.job_id)
}

/// An environment's CloudFormation target as if it were an environment of its own.
pub fn stack_job(job: &Job, target: &Target, inputs: &[(String, String)]) -> Result<Job> {
    if target.provider != AMAZON {
        fail!("{} is no CloudFormation stack.", target.id);
    }
    let mut definition = target.body.clone();
    let parameters = definition
        .get_mut("cfnParameters")
        .and_then(Value::as_object_mut);
    if let Some(parameters) = parameters {
        let inputs = inputs.iter().cloned();
        parameters.extend(inputs.map(|(name, value)| (name, value.into())));
    }
    let problem_id = definition["problemId"].as_str().unwrap_or_default();
    let unit = job.unit.is_some().then(|| CloudUnit::of(job)).transpose()?;
    let stack = unit.and_then(|unit| {
        unit.target(&target.id)?
            .stack
            .as_ref()
            .map(Value::to_string)
    });
    Ok(Job {
        job_id: target_deployment_id(job, &target.id),
        problem_id: problem_id.to_owned(),
        unit: stack,
        definition: definition.to_string().into(),
        ..job.clone()
    })
}

/// How organizers and participants see each target of an environment.
pub fn target_views(job: &Job, organizer: bool) -> Result<Vec<Value>> {
    let planned = targets(&job.definition)?;
    let unit = match &job.unit {
        Some(_) => CloudUnit::of(job)?,
        None => CloudUnit::new(&planned, 0),
    };
    let waves = waves(&planned);
    let views = planned.iter().enumerate().map(|(ordinal, target)| {
        let fallback = Deployed::planned(target, 0);
        let deployed = unit.target(&target.id).unwrap_or(&fallback);
        let mut view = object!({
            "targetId": target.id,
            "targetDeploymentId": target_deployment_id(job, &target.id),
            "ordinal": ordinal,
            "provider": target.provider,
            "engine": target.engine,
            "status": deployed.status,
        });
        let updated = (deployed.updated_at > 0).then(|| iso(deployed.updated_at));
        insert_some(&mut view, "updatedAt", updated);
        if organizer {
            insert_some(&mut view, "failureReason", deployed.failure.clone());
            let wave = waves.get(target.id.as_str()).copied().unwrap_or_default();
            view.insert("executionWave".into(), wave.into());
            view.insert("dependsOn".into(), json!(target.depends_on));
            view.insert("dependencyState".into(), waiting(target, &unit).into());
            let inputs: Vec<&String> = target.inputs.keys().collect();
            view.insert("inputParameters".into(), json!(inputs));
        }
        let outputs = deployed.outputs().into_iter().flatten();
        let outputs = outputs.filter(|(name, _)| shown(target, name));
        let outputs = outputs.map(|(name, value)| (name.clone(), value.clone()));
        view.insert("outputs".into(), Value::Object(outputs.collect()));
        Value::Object(view)
    });
    Ok(views.collect())
}

/// Whether an output is no secret of the problem or of the host.
pub fn shown(target: &Target, output: &str) -> bool {
    !target.sensitive.iter().any(|name| name == output) && !private_output_key(output)
}

/// Where a target stands among those it depends on.
fn waiting(target: &Target, unit: &CloudUnit) -> &'static str {
    let status = |id: &String| unit.target(id).map(|target| target.status);
    match status(&target.id) {
        Some(TargetStatus::Complete) => return "complete",
        Some(TargetStatus::InProgress) => return "running",
        Some(TargetStatus::Failed) => return "blocked",
        _ => {}
    }
    let needed: Vec<_> = target.depends_on.iter().map(status).collect();
    if needed.contains(&Some(TargetStatus::Failed)) {
        "blocked"
    } else if needed.iter().all(|it| *it == Some(TargetStatus::Complete)) {
        "ready"
    } else {
        "waiting"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str, needs: &[&str]) -> Target {
        Target {
            id: id.to_owned(),
            provider: "gcp".to_owned(),
            engine: "infra-manager".to_owned(),
            depends_on: needs.iter().map(|id| (*id).to_owned()).collect(),
            inputs: Map::new(),
            sensitive: vec!["Password".to_owned()],
            body: Value::Null,
        }
    }

    #[test]
    fn a_target_waits_for_all_that_it_depends_on() {
        let targets = [
            target("last", &["middle", "first"]),
            target("middle", &["first"]),
            target("first", &[]),
        ];
        let waves = waves(&targets);
        assert_eq!([waves["first"], waves["middle"], waves["last"]], [0, 1, 2]);

        let mut unit = CloudUnit::new(&targets, 1);
        let states = |unit: &CloudUnit| {
            let states = targets.iter().map(|target| waiting(target, unit));
            states.collect::<Vec<_>>()
        };
        assert_eq!(states(&unit), ["waiting", "waiting", "ready"]);
        unit.targets[2].status = TargetStatus::Complete;
        assert_eq!(states(&unit), ["waiting", "ready", "complete"]);
        unit.targets[1].status = TargetStatus::Failed;
        assert_eq!(states(&unit), ["blocked", "blocked", "complete"]);
    }

    #[test]
    fn an_input_takes_the_output_of_the_named_target() -> Result<()> {
        let mut last = target("last", &["first"]);
        let binding = json!({ "fromTarget": "first", "output": "Url" });
        last.inputs.insert("origin".into(), binding);
        let targets = [target("first", &[]), last];
        let mut unit = CloudUnit::new(&targets, 1);
        assert!(unit.inputs(&targets[1]).is_err());
        unit.targets[0].outputs = Some(object!({ "Url": "https://a.example" }));
        let inputs = unit.inputs(&targets[1])?;
        assert_eq!(inputs, [("origin".into(), "https://a.example".into())]);
        assert!(shown(&targets[0], "Url") && !shown(&targets[0], "Password"));
        Ok(())
    }
}
