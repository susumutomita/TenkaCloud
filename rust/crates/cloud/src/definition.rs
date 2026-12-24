//! The reviewed CloudFormation problems and their definitions, as events pin them.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{Snapshot, public_catalog_entry, read_metadata, skill_catalog};
use tenkacloud_core::cloud::EndpointSlot;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{Num, insert_some, number, trim};
use tenkacloud_core::model::{
    Problem, Runtime, organizer_problem_content, project_problem_authors,
};
use tenkacloud_core::score::Policy;
use tenkacloud_files::io_fault;

/// What the connected Simulator can run and open.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// Signing services its native SDK sessions accept.
    pub services: Vec<String>,
    /// It reported a configured Battle VM runtime.
    pub battle: bool,
}

struct Reviewed {
    problem_id: &'static str,
    folder: &'static str,
    /// Services participants call directly, beyond CloudFormation, STS and SSM.
    services: &'static [&'static str],
    /// Needs a real guest, probes and a terminal.
    battle: bool,
}

/// Extending this list requires a rehearsal of the unchanged problem on the Simulator, and a
/// review of its template's cost and blast radius.
const REVIEWED: [Reviewed; 3] = [
    Reviewed {
        problem_id: "hello-world",
        folder: "challenges",
        services: &[],
        battle: false,
    },
    Reviewed {
        problem_id: "hello-world-battle",
        folder: "battles",
        services: &[],
        battle: true,
    },
    Reviewed {
        problem_id: "lambda-settings-viewer",
        folder: "challenges",
        services: &["lambda"],
        battle: false,
    },
];

impl Reviewed {
    fn supported(&self, features: &Features) -> bool {
        (!self.battle || features.battle)
            && self
                .services
                .iter()
                .all(|service| features.services.iter().any(|name| name == service))
    }
}

pub fn supported(problem_id: &str, features: &Features) -> bool {
    REVIEWED
        .iter()
        .any(|entry| entry.problem_id == problem_id && entry.supported(features))
}

pub fn is_battle(problem_id: &str) -> bool {
    REVIEWED
        .iter()
        .any(|entry| entry.problem_id == problem_id && entry.battle)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Hint {
    pub id: String,
    pub content: String,
    pub penalty: Num,
    #[serde(default)]
    pub i18n: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum Scoring {
    #[serde(rename = "flag")]
    Flag {
        points: Num,
        wrong_answer_penalty: Num,
        hints: Vec<Hint>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    #[serde(rename = "uptime-flat")]
    UptimeFlat { points_per_success: Num },
}

/// A pinned definition, read back from an event or a job.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackDefinition {
    pub problem_id: String,
    pub template_body: String,
    pub cfn_parameters: Map<String, Value>,
    pub name: String,
    #[serde(default)]
    pub authors: Option<Value>,
    pub instructions: String,
    #[serde(default)]
    pub english: Option<Value>,
    #[serde(default)]
    pub score_floor: Option<Num>,
    /// The stack output holding the flag. Participants never see it through the host.
    #[serde(default)]
    flag_output_key: Option<String>,
    pub scoring: Scoring,
}

impl StackDefinition {
    pub fn parse(definition: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(definition)?;
        if matches!(parsed.scoring, Scoring::Flag { .. }) && parsed.flag_output_key.is_none() {
            fail!(
                "{}'s pinned definition names no flag output.",
                parsed.problem_id
            );
        }
        Ok(parsed)
    }
    /// `None` for a Battle, which has no flag.
    pub fn flag_key(&self) -> Option<&str> {
        match self.scoring {
            Scoring::Flag { .. } => self.flag_output_key.as_deref(),
            Scoring::UptimeFlat { .. } => None,
        }
    }
    pub fn policy(&self) -> Policy {
        Policy {
            problem_id: self.problem_id.clone(),
            floor: self.score_floor.map(|floor| floor.0),
        }
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !trim(text).is_empty())
}

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.is_empty())
}

fn required<'a>(value: Option<&'a Value>, field: &str) -> Result<&'a str> {
    match text(value) {
        Some(text) => Ok(text),
        None => fail!("{field} must be a non-empty string"),
    }
}

fn non_negative(value: Option<&Value>, field: &str, fallback: Option<f64>) -> Result<f64> {
    let candidate = match value {
        None => fallback,
        Some(value) => value.as_f64(),
    };
    match candidate.filter(|number| number.is_finite() && *number >= 0.0) {
        Some(number) => Ok(number),
        None => fail!("{field} must be a non-negative number"),
    }
}

fn english(metadata: &Map<String, Value>) -> Option<&Value> {
    metadata.get("i18n")?.get("en")
}

fn hints(metadata: &Map<String, Value>, scoring: &Value) -> Result<Vec<Value>> {
    let Some(hints) = scoring.get("hints") else {
        return Ok(Vec::new());
    };
    let Some(hints) = hints.as_array() else {
        fail!("scoring.hints must be an array")
    };
    let translations: Vec<(&str, &str)> = english(metadata)
        .and_then(|english| english.get("hints")?.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| Some((text(entry.get("id"))?, text(entry.get("content"))?)))
                .collect()
        })
        .unwrap_or_default();
    hints
        .iter()
        .enumerate()
        .map(|(index, hint)| {
            if !hint.is_object() && !hint.is_array() {
                fail!("scoring.hints[{index}] must be an object");
            }
            let field = |name: &str| format!("scoring.hints[{index}].{name}");
            let id = required(hint.get("id"), &field("id"))?;
            let content = required(hint.get("content"), &field("content"))?;
            let penalty = non_negative(hint.get("penalty"), &field("penalty"), Some(0.0))?;
            let mut result = tenkacloud_core::object!({
                "id": id,
                "content": content,
                "penalty": number(penalty),
            });
            // The last translation of an ID wins.
            let translated = translations.iter().rev().find(|(key, _)| *key == id);
            if let Some((_, content)) = translated {
                result.insert(
                    "i18n".into(),
                    serde_json::json!({ "en": { "content": content } }),
                );
            }
            Ok(Value::Object(result))
        })
        .collect()
}

fn add_flag_scoring(
    definition: &mut Map<String, Value>,
    problem_id: &str,
    metadata: &Map<String, Value>,
) -> Result<()> {
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    let (Some("flag"), Some(output)) = (
        scoring.get("kind").and_then(Value::as_str),
        scoring.get("flagOutputKey").and_then(Value::as_str),
    ) else {
        fail!("{problem_id}'s scoring contract changed; review cloud hosting support.")
    };
    let points = non_negative(scoring.get("points"), "scoring.points", None)?;
    if points <= 0.0 {
        fail!("scoring.points must be greater than zero");
    }
    let penalty = non_negative(
        scoring.get("wrongAnswerPenalty"),
        "scoring.wrongAnswerPenalty",
        Some(0.0),
    )?;
    let mut result = tenkacloud_core::object!({
        "kind": "flag",
        "points": number(points),
        "wrongAnswerPenalty": number(penalty),
        "hints": hints(metadata, scoring)?,
    });
    let reveal = scoring.get("hintReveal").and_then(Value::as_str);
    let reveal = reveal.filter(|mode| matches!(*mode, "flat" | "sequential"));
    insert_some(&mut result, "hintReveal", reveal);
    definition.insert("flagOutputKey".into(), output.into());
    definition.insert("scoring".into(), Value::Object(result));
    Ok(())
}

fn endpoint_slot(value: &Value) -> Option<EndpointSlot> {
    let slot = nonempty(value.get("slot"))?;
    let default = value.get("default")?;
    if default.get("from").and_then(Value::as_str) != Some("cfn-output") {
        return None;
    }
    let string = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    Some(EndpointSlot {
        slot: slot.to_owned(),
        default: tenkacloud_core::cloud::SlotDefault {
            from: "cfn-output".into(),
            key: nonempty(default.get("key"))?.to_owned(),
            append_path: string(default.get("appendPath")),
        },
        overridable: value.get("overridable") == Some(&Value::Bool(true)),
        label: string(value.get("label")),
        description: string(value.get("description")),
    })
}

fn flat_endpoint(value: &Value) -> Option<Map<String, Value>> {
    let path = value.get("path")?.as_str()?;
    let statuses: Vec<Value> = value
        .get("expectStatus")?
        .as_array()?
        .iter()
        .filter(|status| status.is_number())
        .cloned()
        .collect();
    let slot = nonempty(value.get("slot"));
    let output = nonempty(value.get("outputKey"));
    if statuses.is_empty() || (slot.is_none() && output.is_none()) {
        return None;
    }
    let mut result = Map::new();
    insert_some(&mut result, "slot", slot);
    insert_some(&mut result, "outputKey", output);
    result.insert("path".into(), path.into());
    result.insert("expectStatus".into(), Value::Array(statuses));
    let points = value.get("pointsPerSuccess").and_then(Value::as_f64);
    let points = points.filter(|points| *points > 0.0).map(number);
    insert_some(&mut result, "pointsPerSuccess", points);
    Some(result)
}

/// `hint-N` strings and `{ id, content, penalty }` objects; malformed entries are dropped.
fn progressive_hints(value: Option<&Value>) -> Option<Value> {
    let hints: Vec<Value> = value?
        .as_array()?
        .iter()
        .enumerate()
        .filter_map(|(index, hint)| {
            if let Some(content) = hint.as_str() {
                let id = format!("hint-{}", index + 1);
                return Some(serde_json::json!({ "id": id, "content": content, "penalty": 0 }));
            }
            let id = nonempty(hint.get("id"))?;
            let content = nonempty(hint.get("content"))?;
            let penalty = hint.get("penalty").and_then(Value::as_f64);
            let penalty = penalty.filter(|value| *value >= 0.0).unwrap_or(0.0).floor();
            Some(serde_json::json!({ "id": id, "content": content, "penalty": number(penalty) }))
        })
        .collect();
    (!hints.is_empty()).then_some(Value::Array(hints))
}

fn uptime_scoring(value: &Value) -> Option<Map<String, Value>> {
    if value.get("kind").and_then(Value::as_str) != Some("uptime-flat") {
        return None;
    }
    let endpoints: Vec<Value> = value
        .get("endpoints")?
        .as_array()?
        .iter()
        .filter_map(flat_endpoint)
        .map(Value::Object)
        .collect();
    let points = value.get("pointsPerSuccess")?.as_f64()?;
    if endpoints.is_empty() || points <= 0.0 {
        return None;
    }
    let mut result = tenkacloud_core::object!({
        "kind": "uptime-flat",
        "endpoints": endpoints,
        "pointsPerSuccess": number(points),
    });
    let penalty = value.get("failurePenalty").and_then(Value::as_f64);
    insert_some(&mut result, "failurePenalty", penalty.map(number));
    insert_some(&mut result, "hints", progressive_hints(value.get("hints")));
    Some(result)
}

fn add_uptime_scoring(
    definition: &mut Map<String, Value>,
    problem_id: &str,
    metadata: &Map<String, Value>,
) -> Result<()> {
    let scoring = metadata.get("scoring").and_then(uptime_scoring);
    let declared = metadata.get("endpoints").and_then(Value::as_array);
    let (Some(scoring), Some(declared)) = (scoring, declared) else {
        fail!("{problem_id}'s uptime contract changed; review cloud hosting support.")
    };
    let slots: Option<Vec<EndpointSlot>> = declared.iter().map(endpoint_slot).collect();
    let names = |names: Vec<Option<&str>>| names == [Some("frontend"), Some("api")];
    let scored = scoring
        .get("endpoints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|endpoint| endpoint.get("slot").and_then(Value::as_str))
        .collect();
    let slots = slots.filter(|slots| {
        names(slots.iter().map(|slot| Some(slot.slot.as_str())).collect()) && names(scored)
    });
    let Some(slots) = slots else {
        fail!("{problem_id}'s required endpoint slots changed; review cloud hosting support.")
    };
    definition.insert("endpoints".into(), serde_json::to_value(slots)?);
    definition.insert("scoring".into(), Value::Object(scoring));
    definition.insert("hostHintOutputKey".into(), "Ec2HostHint".into());
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|error| io_fault(path, &error))
}

fn stack_problem(entry: &Reviewed, source: &Snapshot) -> Result<Problem> {
    let problem_id = entry.problem_id;
    let directory = source.problem_root.join(entry.folder).join(problem_id);
    let metadata = read_metadata(&directory)?;
    let field = |name: &str| {
        let value = metadata.get(name).and_then(Value::as_str);
        value.ok_or_else(|| Fault::internal(format!("{problem_id}'s metadata has no {name}.")))
    };
    let list = |name: &str| {
        let value = metadata.get(name).filter(|value| !value.is_null());
        value.cloned().unwrap_or_else(|| Value::Array(Vec::new()))
    };
    let parameters = metadata
        .get("cfnParameters")
        .filter(|value| !value.is_null());
    let mut definition = tenkacloud_core::object!({
        "kind": "cloudformation",
        "source": source.revision,
        "problemId": problem_id,
        "templateBody": read(&directory.join(field("cfnTemplate")?))?,
        "cfnParameters": parameters.cloned().unwrap_or_else(|| Value::Object(Map::new())),
        "name": field("name")?,
    });
    let authors = project_problem_authors(metadata.get("authors"));
    insert_some(&mut definition, "authors", authors);
    definition.insert("instructions".into(), field("instructions")?.into());
    // Picked, not filtered: the author-only description never reaches participants.
    let mut translated = Map::new();
    if let Some(english) = english(&metadata) {
        insert_some(&mut translated, "name", text(english.get("name")));
        let instructions = text(english.get("instructions"));
        insert_some(&mut translated, "instructions", instructions);
    }
    if !translated.is_empty() {
        definition.insert("english".into(), Value::Object(translated));
    }
    definition.insert("disruptions".into(), list("disruptions"));
    definition.insert("phases".into(), list("phases"));
    if problem_id == "hello-world" {
        definition.insert("scoreFloor".into(), 0.into());
    }
    if entry.battle {
        add_uptime_scoring(&mut definition, problem_id, &metadata)?;
    } else {
        add_flag_scoring(&mut definition, problem_id, &metadata)?;
    }
    let definition = Value::Object(definition).to_string();
    Ok(Problem {
        problem_id: problem_id.to_owned(),
        name: field("name")?.to_owned(),
        public_catalog: Some(public_catalog_entry(&metadata, &directory)?),
        skill_catalog: skill_catalog(&metadata, &definition)?,
        organizer_content: organizer_problem_content(&metadata),
        runtime: Some(Runtime::Cloudformation),
        definition,
        extra: Map::new(),
    })
}

/// The reviewed problems of the selected catalogs that this Simulator can run.
pub fn stack_catalog(snapshots: &[Snapshot], features: &Features) -> Result<Vec<Problem>> {
    let mut problems = Vec::new();
    for source in snapshots {
        for entry in REVIEWED.iter().filter(|entry| entry.supported(features)) {
            let directory = source
                .problem_root
                .join(entry.folder)
                .join(entry.problem_id);
            if directory.join("metadata.json").exists() {
                problems.push(stack_problem(entry, source)?);
            }
        }
    }
    Ok(problems)
}
