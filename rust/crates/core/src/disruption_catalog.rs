//! Declared disruptions of a pinned problem, and the exact resources one of them may touch.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::cloud::StackUnit;
use crate::engine::{ActionKind, DisruptionDispatch, DisruptionTarget};
use crate::error::{Result, refuse_as};
use crate::js::{Num, sha256_hex};
use crate::model::{Job, JobStatus, Problem, Team, authority_unavailable, checked_authority};
use crate::pinned::Definition;
use crate::scoring::uptime_definition;
use crate::{bail, fail};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub name: String,
    pub after_minutes: Num,
    /// Where services are asked for their score from then on.
    #[serde(skip)]
    pub score_path: Option<String>,
    /// The platforms that earn less from then on.
    #[serde(skip)]
    pub degraded: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Trigger {
    AfterDeploy { after_minutes: Num },
    TeamScoreAbove { threshold: Num },
    PhaseEntered { phase_name: String },
}

impl Trigger {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::AfterDeploy { .. } => "after-deploy",
            Self::TeamScoreAbove { .. } => "team-score-above",
            Self::PhaseEntered { .. } => "phase-entered",
        }
    }
    pub fn matches(&self, score: f64, elapsed_min: f64, phase: Option<&Phase>) -> bool {
        match self {
            Self::AfterDeploy { after_minutes } => elapsed_min >= after_minutes.0,
            Self::TeamScoreAbove { threshold } => score > threshold.0,
            Self::PhaseEntered { phase_name } => {
                phase.is_some_and(|phase| &phase.name == phase_name)
            }
        }
    }
}

/// Mandatory: no injected fault persists.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Revert {
    pub after_seconds: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param_template: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub kind: ActionKind,
    pub target_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param_template: Option<Map<String, Value>>,
    pub revert: Revert,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Effect {
    /// Every minute that is scored in this time earns less.
    Penalty { points: Num, duration_seconds: Num },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recurrence {
    pub interval_minutes: i64,
    pub max_fires: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disruption {
    pub id: String,
    pub name: String,
    pub event_detail_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_after_minutes: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_editable: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triggers: Option<Vec<Trigger>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    /// What it does to the scores, with a command or instead of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<Recurrence>,
}

fn string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}
fn num(value: Option<&Value>) -> Option<Num> {
    value.and_then(Value::as_f64).map(Num)
}
fn plain(value: Option<&Value>) -> Option<Map<String, Value>> {
    value.and_then(Value::as_object).cloned()
}

fn trigger(value: &Value) -> Option<Trigger> {
    match value.get("kind")?.as_str()? {
        "after-deploy" => num(value.get("afterMinutes"))
            .map(|after_minutes| Trigger::AfterDeploy { after_minutes }),
        "team-score-above" => {
            num(value.get("threshold")).map(|threshold| Trigger::TeamScoreAbove { threshold })
        }
        "phase-entered" => {
            string(value.get("phaseName")).map(|phase_name| Trigger::PhaseEntered { phase_name })
        }
        _ => None,
    }
}

/// `None` unless the declaration can be executed and reverted safely.
fn action(value: Option<&Value>) -> Option<Action> {
    let value = value?.as_object()?;
    let kind = serde_json::from_value(value.get("kind")?.clone()).ok()?;
    let revert = value.get("revert")?.as_object()?;
    Some(Action {
        kind,
        target_ref: string(value.get("targetRef")).filter(|target| !target.is_empty())?,
        document_name: string(value.get("documentName")),
        function_ref: string(value.get("functionRef")),
        param_template: plain(value.get("paramTemplate")),
        revert: Revert {
            after_seconds: num(revert.get("afterSeconds")).filter(|seconds| seconds.0 > 0.0)?,
            document_name: string(revert.get("documentName")),
            param_template: plain(revert.get("paramTemplate")),
        },
    })
}

fn effect(value: Option<&Value>) -> Option<Effect> {
    let value = value?.as_object()?;
    let points = num(value.get("points")).filter(|points| points.0 > 0.0)?;
    let duration_seconds = num(value.get("durationSeconds"))
        .filter(|seconds| seconds.0 > 0.0 && seconds.0 <= 3600.0)?;
    (value.get("kind").and_then(Value::as_str) == Some("penalty")).then_some(Effect::Penalty {
        points,
        duration_seconds,
    })
}

fn recurrence(value: Option<&Value>) -> Option<Recurrence> {
    let value = value?;
    let whole = |key: &str, max: i64| {
        crate::js::safe_integer(value.get(key)?).filter(|number| (1..=max).contains(number))
    };
    Some(Recurrence {
        interval_minutes: whole("intervalMinutes", 1440)?,
        max_fires: whole("maxFires", 60)?,
    })
}

fn disruption(value: &Value) -> Option<Disruption> {
    let triggers = value.get("triggers").and_then(Value::as_array);
    let triggers: Option<Vec<Trigger>> =
        triggers.map(|entries| entries.iter().filter_map(trigger).collect());
    Some(Disruption {
        id: string(value.get("id"))?,
        name: string(value.get("name"))?,
        event_detail_type: string(value.get("eventDetailType"))?,
        description: string(value.get("description")),
        default_after_minutes: num(value.get("defaultAfterMinutes")),
        operator_editable: value
            .get("operatorEditable")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            }),
        parameters: plain(value.get("parameters")),
        public_hint: value.get("publicHint").and_then(Value::as_bool),
        triggers: triggers.filter(|entries| !entries.is_empty()),
        action: action(value.get("action")),
        effect: effect(value.get("effect")),
        recurrence: recurrence(value.get("recurrence")),
    })
}

/// A list the event pinned; `None` stands for an entry that `read` could not read exactly.
fn declared<T>(
    definition: &Definition,
    (key, what): (&str, &str),
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>> {
    let invalid = || {
        refuse_as(
            422,
            format!("Pinned {what} metadata is invalid."),
            "invalid_disruption",
        )
    };
    match definition.outline()?.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => {
            let entries = entries.iter();
            entries
                .map(|raw| read(raw).ok_or_else(invalid))
                .collect::<Result<_>>()
        }
        Some(_) => fail!("Pinned {key} metadata is not a list."),
    }
}

fn phase(raw: &Value) -> Option<Phase> {
    let effect = &raw["effect"];
    let degraded = effect["switchPlatformToDegraded"].as_array();
    let degraded = degraded.into_iter().flatten().filter_map(Value::as_str);
    Some(Phase {
        name: string(raw.get("name"))?,
        after_minutes: num(raw.get("afterMinutes"))?,
        score_path: string(effect.get("scorePathOverride")),
        degraded: degraded.map(str::to_owned).collect(),
    })
}

pub fn declared_phases(definition: &Definition) -> Result<Vec<Phase>> {
    declared(definition, ("phases", "phase"), phase)
}

/// The disruptions and phases the event pinned; refuses metadata it cannot read exactly.
pub fn declared_disruptions(problem: &Problem) -> Result<(Vec<Disruption>, Vec<Phase>)> {
    let definition = &problem.definition;
    let disruptions = declared(definition, ("disruptions", "disruption"), disruption)?;
    Ok((disruptions, declared_phases(definition)?))
}

/// The phase a team is in `elapsed_min` minutes after it could begin to play.
pub fn current_phase(phases: &[Phase], elapsed_min: f64) -> Option<&Phase> {
    let mut ordered: Vec<&Phase> = phases.iter().collect();
    ordered.sort_by(|a, b| a.after_minutes.0.total_cmp(&b.after_minutes.0));
    ordered
        .into_iter()
        .rfind(|phase| phase.after_minutes.0 <= elapsed_min)
}

/// Why this host cannot run this declaration of the problem, if it cannot.
pub fn unsupported_disruption(
    problem: &Problem,
    disruption: &Disruption,
    runs: &dyn Fn(ActionKind) -> bool,
) -> Result<Option<&'static str>> {
    let Disruption { action, effect, .. } = disruption;
    if action.is_none() && effect.is_none() {
        return Ok(Some("no_action"));
    }
    if action.as_ref().is_some_and(|action| !runs(action.kind)) {
        return Ok(Some("unsupported_action"));
    }
    // Only a problem that is scored every minute has something to take points off.
    if effect.is_some() && uptime_definition(&problem.definition)?.is_none() {
        return Ok(Some("unsupported_scoring_effect"));
    }
    let late = |action: &&Action| action.revert.after_seconds.0 > 3600.0;
    let late = action.as_ref().filter(late);
    Ok(late.map(|_| "unsupported_revert_interval"))
}

pub fn disruption_parameters(
    declaration: &Disruption,
    overrides: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let mut values = declaration.parameters.clone().unwrap_or_default();
    for (key, value) in overrides {
        let prior = values.get(key);
        if prior == Some(value) {
            continue;
        }
        if !declaration
            .operator_editable
            .iter()
            .flatten()
            .any(|editable| editable == key)
        {
            bail!(400, "invalid_parameters" => "Parameter {key} is not operator-editable.");
        }
        let numeric = value.as_f64().is_some_and(|number| number >= 0.0);
        if !numeric || prior.is_some_and(|prior| !prior.is_number()) {
            bail!(400, "invalid_parameters" => "Host disruption overrides must be nonnegative numeric parameters.");
        }
        values.insert(key.clone(), value.clone());
    }
    Ok(values)
}

static PLACEHOLDER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([0-9A-Za-z_]+)\s*\}\}").ok());

fn substitute(value: &Value, parameters: &Map<String, Value>) -> Result<Value> {
    Ok(match value {
        Value::String(text) => {
            let Some(pattern) = &*PLACEHOLDER else {
                fail!("Invalid placeholder pattern.")
            };
            let mut result = String::with_capacity(text.len());
            let mut from = 0;
            for captures in pattern.captures_iter(text) {
                let (Some(whole), Some(key)) = (captures.get(0), captures.get(1)) else {
                    continue;
                };
                let key = key.as_str();
                let Some(parameter) = parameters.get(key) else {
                    bail!(422, "invalid_parameters" => "disruption action placeholder {{{{{key}}}}} has no value in the fired parameters");
                };
                result.push_str(&text[from..whole.start()]);
                result.push_str(&crate::js::to_text(parameter));
                from = whole.end();
            }
            result.push_str(&text[from..]);
            Value::String(result)
        }
        Value::Array(entries) => entries
            .iter()
            .map(|entry| substitute(entry, parameters))
            .collect::<Result<_>>()?,
        Value::Object(entries) => Value::Object(substitute_all(entries, parameters)?),
        other => other.clone(),
    })
}

fn substitute_all(
    template: &Map<String, Value>,
    parameters: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    template
        .iter()
        .map(|(key, value)| Ok((key.clone(), substitute(value, parameters)?)))
        .collect()
}

/// The inject and revert commands, with their target read from this team's own stack outputs.
fn dispatches(
    action: &Action,
    parameters: &Map<String, Value>,
    unit: &StackUnit,
) -> Result<(DisruptionDispatch, DisruptionDispatch)> {
    let lambda = action.kind == ActionKind::LambdaInvoke;
    let reference = action
        .function_ref
        .as_ref()
        .filter(|_| lambda)
        .unwrap_or(&action.target_ref);
    let Some(target) = unit.output(reference).filter(|value| !value.is_empty()) else {
        let label = if lambda {
            "functionRef/targetRef"
        } else {
            "targetRef"
        };
        bail!(422, "invalid_target" => "disruption action {label}=\"{reference}\" not found in team stackOutputs");
    };
    let named = |name: &Option<String>| name.clone().filter(|name| !name.is_empty());
    let params = |template: &Option<Map<String, Value>>| match template {
        Some(template) => substitute_all(template, parameters),
        None => Ok(Map::new()),
    };
    let inject = DisruptionDispatch {
        kind: action.kind,
        target: target.to_owned(),
        document_name: named(&action.document_name),
        params: params(&action.param_template)?,
    };
    let revert = DisruptionDispatch {
        document_name: named(&action.revert.document_name).or_else(|| inject.document_name.clone()),
        params: params(&action.revert.param_template)?,
        ..inject.clone()
    };
    Ok((inject, revert))
}

fn region(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    matches!(parts.as_slice(), [area, zone, number]
        if ["af", "ap", "ca", "eu", "il", "me", "mx", "sa", "us"].contains(area)
            && !zone.is_empty()
            && zone.bytes().all(|byte| byte.is_ascii_lowercase())
            && (1..=2).contains(&number.len())
            && number.bytes().all(|byte| byte.is_ascii_digit()))
}

fn instance_id(value: &str) -> bool {
    value.strip_prefix("i-").is_some_and(|id| {
        matches!(id.len(), 8 | 17)
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// The name of a function of this account, given by itself or as an ARN.
fn function_name<'a>(value: &'a str, unit: &StackUnit) -> Option<&'a str> {
    let StackUnit {
        region, account_id, ..
    } = unit;
    let own = format!("arn:aws:lambda:{region}:{account_id}:function:");
    let name = value.strip_prefix(&own).unwrap_or(value);
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    ((1..=64).contains(&name.len()) && name.bytes().all(plain)).then_some(name)
}

/// The exact resources of the team that the declared output names.
fn named_resources(
    kind: ActionKind,
    output: &str,
    unit: &StackUnit,
    stack_id: &str,
) -> Result<Vec<String>> {
    match kind {
        ActionKind::SsmRunCommand => {
            let ids = output.split(',').map(|id| crate::js::trim(id).to_owned());
            let ids: BTreeSet<String> = ids.collect();
            if ids.len() > 50 || !ids.iter().all(|id| instance_id(id)) {
                bail!(422, "invalid_target" => "The declared output must name concrete EC2 instance IDs.");
            }
            Ok(ids.into_iter().collect())
        }
        ActionKind::LambdaInvoke => match function_name(output, unit) {
            Some(name) => Ok(vec![name.to_owned()]),
            None => {
                bail!(422, "invalid_target" => "The declared output must name one Lambda function of the team's account, without a version.")
            }
        },
        ActionKind::CfnStackUpdate if output == unit.stack_name || output == stack_id => {
            Ok(vec![stack_id.to_owned()])
        }
        ActionKind::CfnStackUpdate => {
            bail!(422, "invalid_target" => "The declared output must name the team's own stack.")
        }
    }
}

/// Pins the concrete resources and deployment generation, so a later rebuild is never touched.
pub fn pin_disruption(
    problem: &Problem,
    declaration: &Disruption,
    parameters: &Map<String, Value>,
    team: &Team,
    job: &Job,
) -> Result<DisruptionTarget> {
    let raw = job.unit.as_deref().unwrap_or("null");
    let Ok(raw) = serde_json::from_str::<Value>(raw) else {
        bail!(409, "invalid_target" => "The retained deployment is invalid.");
    };
    let unit = serde_json::from_value::<StackUnit>(raw)
        .ok()
        .filter(|unit| {
            unit.kind == "cloudformation"
                && unit.account_id.len() == 12
                && unit.account_id.bytes().all(|byte| byte.is_ascii_digit())
                && region(&unit.region)
                && unit.stack_id.as_ref().is_some_and(|id| !id.is_empty())
                && unit
                    .outputs
                    .as_ref()
                    .is_some_and(|all| all.values().all(Value::is_string))
                && checked_authority(unit.simulator_authority.as_ref()).is_ok()
        });
    let ready = job.status == JobStatus::Complete
        && job.operation.is_none()
        && job.definition == problem.definition
        && job.team_id == team.team_id
        && job.event_id == team.event_id
        && job.problem_id == problem.problem_id;
    let deployed_at = job.deployed_at.filter(|at| *at != 0 && ready);
    let (Some(unit), Some(deployed_at)) = (unit, deployed_at) else {
        bail!(409, "no_deployment" => "The team's pinned cloud environment is not ready.");
    };
    let aws = team.aws.as_ref();
    let authority = checked_authority(aws.and_then(|aws| aws.simulator_authority.as_ref()))?;
    if unit.simulator_authority != authority {
        return Err(authority_unavailable());
    }
    let owned = aws.filter(|aws| {
        aws.account_id == unit.account_id
            && unit.role_arn == format!("arn:aws:iam::{}:role/{}", unit.account_id, aws.role_name)
    });
    let prefix = format!(
        "arn:aws:cloudformation:{}:{}:stack/",
        unit.region, unit.account_id
    );
    let stack_id = unit
        .stack_id
        .clone()
        .filter(|id| owned.is_some() && id.starts_with(&prefix));
    let Some(stack_id) = stack_id else {
        bail!(409, "invalid_target" => "The cloud environment does not match the team's account.");
    };
    let (mut inject, mut revert) = match &declaration.action {
        Some(action) => dispatches(action, parameters, &unit)?,
        None => Default::default(),
    };
    let named = match &declaration.action {
        Some(action) => named_resources(action.kind, &inject.target, &unit, &stack_id)?,
        None => Vec::new(),
    };
    // A command keeps the declared list of its servers; the others go by the exact name.
    if let [name] = &*named
        && inject.kind != ActionKind::SsmRunCommand
    {
        inject.target.clone_from(name);
        revert.target.clone_from(name);
    }
    let resource = |id: &String| format!("{}:{}:{id}", unit.account_id, unit.region);
    let resources = named.iter().map(resource).collect();
    Ok(DisruptionTarget {
        simulator_authority: unit.simulator_authority,
        job_id: job.job_id.clone(),
        event_id: job.event_id.clone(),
        team_id: job.team_id.clone(),
        stack_id,
        unit_hash: sha256_hex(job.unit.as_deref().unwrap_or("")),
        deployed_at,
        account_id: unit.account_id,
        region: unit.region,
        role_arn: unit.role_arn,
        resources,
        inject,
        revert,
        after_seconds: declaration
            .action
            .as_ref()
            .map_or(Num(0.0), |action| action.revert.after_seconds),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn placeholders_take_fired_values_and_refuse_unknown_names() {
        let parameters = crate::object!({ "seconds": 5, "mode": "slow" });
        let template = json!({ "commands": ["sleep {{ seconds }} --{{mode}}"] });
        assert_eq!(
            substitute(&template, &parameters).ok(),
            Some(json!({ "commands": ["sleep 5 --slow"] }))
        );
        assert!(substitute(&json!("{{missing}}"), &parameters).is_err());
    }

    #[test]
    fn only_the_five_character_classes_of_ids_and_regions_pass() {
        assert!(instance_id("i-0123456789abcdef0") && instance_id("i-01234567"));
        assert!(!instance_id("i-0123456G") && !instance_id("vol-01234567"));
        assert!(region("ap-northeast-1") && !region("cn-north-1") && !region("us-east-"));
    }
}
