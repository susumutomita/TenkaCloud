//! Turns the reviewed problems of the selected catalogs into the definitions events pin.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    Snapshot, problem_directories, public_catalog_entry, read_metadata, skill_catalog,
};
use tenkacloud_core::cloud::EndpointSlot;
use tenkacloud_core::coordination::{is_reviewed_battle, shares_a_plugin};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{Num, insert_some, number};
use tenkacloud_core::model::{
    Problem, Runtime, organizer_problem_content, project_problem_authors,
};
use tenkacloud_core::presentation::{
    english, hint_reveal, hint_translations, hints, non_negative, required, text,
};
use tenkacloud_core::scoring::{UPTIME_KINDS, UptimeScoring, uptime_definition};
use tenkacloud_files::io_fault;

use crate::definition::{Features, Flag, REVIEWED, Reviewed};

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.is_empty())
}

/// The points of one answer, and what a wrong one costs.
fn stakes(scoring: &Value, field: &str) -> Result<(Num, Num)> {
    let points = non_negative(scoring.get("points"), &format!("{field}.points"), None)?;
    if points <= 0.0 {
        fail!("{field}.points must be greater than zero");
    }
    let name = format!("{field}.wrongAnswerPenalty");
    let penalty = non_negative(scoring.get("wrongAnswerPenalty"), &name, Some(0.0))?;
    Ok((Num(points), Num(penalty)))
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
    let (points, penalty) = stakes(scoring, "scoring")?;
    let translations = english(metadata).and_then(|english| english.get("hints"));
    let translations = hint_translations(translations);
    let mut result = tenkacloud_core::object!({
        "kind": "flag",
        "points": points,
        "wrongAnswerPenalty": penalty,
        "hints": hints(scoring.get("hints"), &translations)?,
    });
    insert_some(&mut result, "hintReveal", hint_reveal(scoring));
    definition.insert("flagOutputKey".into(), output.into());
    definition.insert("scoring".into(), Value::Object(result));
    Ok(())
}

fn add_multi_flag_scoring(definition: &mut Map<String, Value>, scoring: &Value) -> Result<()> {
    let flags = scoring["flags"].as_array().map_or(&[][..], Vec::as_slice);
    let flag = |(index, flag): (usize, &Value)| {
        let field = format!("scoring.flags[{index}]");
        let named = |name: &str| {
            let value = required(flag.get(name), &format!("{field}.{name}"));
            value.map(str::to_owned)
        };
        let (points, wrong_answer_penalty) = stakes(flag, &field)?;
        Ok(Flag {
            id: named("id")?,
            label: named("label")?,
            flag_output_key: named("flagOutputKey")?,
            points,
            wrong_answer_penalty,
            hints: hints(flag.get("hints"), &HashMap::new())?,
        })
    };
    let flags = flags.iter().enumerate().map(flag);
    let flags = flags.collect::<Result<Vec<Flag>>>()?;
    let distinct = |names: Vec<&str>| {
        let mut seen = HashSet::new();
        names.into_iter().all(|name| seen.insert(name))
    };
    let hints = flags.iter().flat_map(|flag| &flag.hints);
    let sound = !flags.is_empty()
        && distinct(flags.iter().map(|flag| flag.id.as_str()).collect())
        && distinct(
            flags
                .iter()
                .map(|flag| flag.flag_output_key.as_str())
                .collect(),
        )
        && distinct(hints.map(|hint| hint.id.as_str()).collect());
    if !sound {
        fail!("scoring.flags must name every answer, its output and its hints once");
    }
    let mut result = tenkacloud_core::object!({ "kind": "multi-flag", "flags": flags });
    insert_some(&mut result, "hintReveal", hint_reveal(scoring));
    definition.insert("scoring".into(), Value::Object(result));
    // Wrong answers never take away what another problem earned.
    definition.insert("scoreFloor".into(), 0.into());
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

/// The rules of a Battle that scores whatever the teams register, as the scorer reads them.
fn add_battle_scoring(
    definition: &mut Map<String, Value>,
    metadata: &Map<String, Value>,
) -> Result<()> {
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    let scoring = match UptimeScoring::deserialize(scoring) {
        Ok(scoring) => scoring,
        Err(error) => fail!("scoring is invalid: {error}"),
    };
    let declared = metadata.get("endpoints").and_then(Value::as_array);
    // Attacks are counted by the stack itself, so there may be nothing to register.
    let optional = matches!(scoring, UptimeScoring::Detection(_));
    let slots: Option<Vec<EndpointSlot>> = declared
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(endpoint_slot)
        .collect();
    let slots = slots.filter(|slots| optional || !slots.is_empty());
    let Some(slots) = slots else {
        fail!("endpoints must name every slot and its stack output");
    };
    definition.insert("endpoints".into(), serde_json::to_value(slots)?);
    definition.insert("scoring".into(), serde_json::to_value(scoring)?);
    // What the scorer could not read every minute is not offered in the first place.
    uptime_definition(&Value::Object(definition.clone()).to_string().into())?;
    Ok(())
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

/// How CloudFormation takes a template that is part of the request.
const TEMPLATE_BYTES: usize = 51_200;

/// The scoring that the reviews of the problems were about, or that of any problem of a catalog.
fn add_scoring(
    definition: &mut Map<String, Value>,
    problem_id: &str,
    metadata: &Map<String, Value>,
) -> Result<()> {
    if let Some(entry) = REVIEWED.iter().find(|entry| entry.problem_id == problem_id) {
        return if entry.battle {
            add_uptime_scoring(definition, problem_id, metadata)
        } else {
            add_flag_scoring(definition, problem_id, metadata)
        };
    }
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    match scoring["kind"].as_str() {
        Some("flag") => add_flag_scoring(definition, problem_id, metadata),
        Some("multi-flag") => add_multi_flag_scoring(definition, scoring),
        Some(kind) if UPTIME_KINDS.contains(&kind) => add_battle_scoring(definition, metadata),
        Some(kind) => fail!("its scoring ({kind}) is not supported"),
        None => fail!("it declares no scoring"),
    }
}

fn directory(entry: &Reviewed, source: &Snapshot) -> PathBuf {
    let folder = if entry.battle {
        "battles"
    } else {
        "challenges"
    };
    source.problem_root.join(folder).join(entry.problem_id)
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|error| io_fault(path, &error))
}

fn stack_problem(
    problem_id: &str,
    directory: &Path,
    source: &Snapshot,
    features: &Features,
) -> Result<Problem> {
    let metadata = read_metadata(directory)?;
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
    let template = read(&directory.join(field("cfnTemplate")?))?;
    if template.len() > TEMPLATE_BYTES {
        fail!("its template is larger than {TEMPLATE_BYTES} bytes");
    }
    let mut definition = tenkacloud_core::object!({
        "kind": "cloudformation",
        "source": source.revision,
        "problemId": problem_id,
        "templateBody": template,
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
        insert_some(&mut translated, "writeup", text(english.get("writeup")));
    }
    if !translated.is_empty() {
        definition.insert("english".into(), Value::Object(translated));
    }
    insert_some(&mut definition, "writeup", text(metadata.get("writeup")));
    definition.insert("disruptions".into(), list("disruptions"));
    definition.insert("phases".into(), list("phases"));
    // On AWS itself participants open the page at its own address.
    let reviewed = REVIEWED.iter().filter(|_| !features.amazon);
    let page = reviewed
        .filter(|entry| entry.problem_id == problem_id)
        .find_map(|entry| entry.page);
    insert_some(&mut definition, "webOutputKey", page);
    if problem_id == "hello-world" {
        definition.insert("scoreFloor".into(), 0.into());
    }
    add_scoring(&mut definition, problem_id, &metadata)?;
    let definition = Value::Object(definition).to_string();
    Ok(Problem {
        problem_id: problem_id.to_owned(),
        name: field("name")?.to_owned(),
        public_catalog: Some(public_catalog_entry(&metadata, directory)?),
        skill_catalog: skill_catalog(&metadata, &definition)?,
        organizer_content: organizer_problem_content(&metadata),
        organizer_metadata: None,
        runtime: Some(Runtime::Cloudformation),
        definition: definition.into(),
        extra: Map::new(),
    })
}

/// What a host can offer of the selected catalogs.
#[derive(Default)]
pub struct StackOffer {
    pub problems: Vec<Problem>,
    /// CloudFormation problems it cannot run, and why.
    pub left_out: Vec<(String, String)>,
}

/// Why this host cannot run a CloudFormation problem that a catalog has for AWS. `None` stands
/// for problems of other runtimes.
fn runs_on_amazon(problem_id: &str, metadata: &Map<String, Value>) -> Option<Result<()>> {
    let runtime = metadata.get("runtime").unwrap_or(&Value::Null);
    if runtime["kind"] == "composite" {
        let targets = runtime["targets"].as_array().into_iter().flatten();
        let providers = targets.filter_map(|target| target["provider"].as_str());
        let others: Vec<&str> = providers.filter(|provider| *provider != "aws").collect();
        return Some(Err(Fault::internal(format!(
            "it also deploys to clouds that this host does not operate: {}",
            others.join(", ")
        ))));
    }
    let provider = runtime["provider"].as_str();
    let stack = metadata.get("cfnTemplate").is_some_and(Value::is_string);
    // A coordination Battle keeps no stack of its own.
    if !stack || !matches!(provider, None | Some("aws")) || is_reviewed_battle(problem_id) {
        return None;
    }
    let checked = || {
        if metadata.get("id").and_then(Value::as_str) != Some(problem_id) {
            fail!("its id is not the name of its directory");
        }
        if metadata.contains_key("interTeamCoordination") && !shares_a_plugin(problem_id) {
            fail!("the part that its teams share runs code of its own, which nobody reviewed");
        }
        Ok(())
    };
    Some(checked())
}

/// The CloudFormation problems of the selected catalogs: on AWS all of them, on a Simulator
/// those that were rehearsed on it.
pub fn stack_offer(snapshots: &[Snapshot], features: &Features) -> Result<StackOffer> {
    let mut offer = StackOffer::default();
    for source in snapshots {
        let mut reviewed = HashSet::new();
        for entry in REVIEWED.iter().filter(|entry| entry.supported(features)) {
            let directory = directory(entry, source);
            if directory.join("metadata.json").exists() {
                let problem = stack_problem(entry.problem_id, &directory, source, features)?;
                offer.problems.push(problem);
                reviewed.insert(entry.problem_id);
            }
        }
        if !features.amazon {
            continue;
        }
        for directory in problem_directories(&source.problem_root)? {
            let name = directory.file_name().and_then(|name| name.to_str());
            let Some(problem_id) = name.filter(|name| !reviewed.contains(name)) else {
                continue;
            };
            if !directory.join("metadata.json").exists() {
                continue;
            }
            let Some(runs) = runs_on_amazon(problem_id, &read_metadata(&directory)?) else {
                continue;
            };
            match runs.and_then(|()| stack_problem(problem_id, &directory, source, features)) {
                Ok(problem) => offer.problems.push(problem),
                Err(reason) => offer.left_out.push((problem_id.into(), reason.to_string())),
            }
        }
    }
    Ok(offer)
}
