//! Turns the reviewed problems of the selected catalogs into the definitions events pin.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    RuntimeTarget, Snapshot, problem_directories, public_catalog_entry, public_metadata,
    read_metadata, runtime_targets, skill_catalog,
};
use tenkacloud_core::cloud::EndpointSlot;
use tenkacloud_core::clouds::{AMAZON, Target};
use tenkacloud_core::coordination::{is_reviewed_battle, shares_a_plugin};
use tenkacloud_core::disruption_catalog::declared_disruptions;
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
use tenkacloud_yaml::section_keys;

use crate::definition::{Features, REVIEWED, Reviewed};
use crate::exercise::Flag;
use crate::local::targets;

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
    // Attacks are counted by the stack itself, and a composite problem names its own outputs, so
    // there may be nothing to register.
    let optional = matches!(
        scoring,
        UptimeScoring::Detection(_) | UptimeScoring::Composite(_)
    );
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

pub(super) fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|error| io_fault(path, &error))
}

fn field<'a>(metadata: &'a Map<String, Value>, name: &str) -> Result<&'a str> {
    let value = metadata.get(name).and_then(Value::as_str);
    value.ok_or_else(|| Fault::internal(format!("its metadata has no {name}")))
}

/// The template of a problem that runs as one stack. It has to take what every stack is given.
pub(super) const USUAL_TEMPLATE: &str = "template.yaml";

/// The names of what a template takes.
pub(super) fn declared_parameters(template: &Path) -> Result<Vec<String>> {
    match section_keys(&read(template)?, "Parameters") {
        Ok(names) => Ok(names),
        Err(error) => fail!("{}: {error}", template.display()),
    }
}

/// The part of a definition that says what CloudFormation gets.
fn stack_body(
    problem_id: String,
    template: &Path,
    metadata: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let template = read(template)?;
    if template.len() > TEMPLATE_BYTES {
        fail!("its template is larger than {TEMPLATE_BYTES} bytes");
    }
    let parameters = metadata.get("cfnParameters");
    let parameters = parameters.filter(|value| !value.is_null()).cloned();
    Ok(tenkacloud_core::object!({
        "kind": "cloudformation",
        "problemId": problem_id,
        "templateBody": template,
        "cfnParameters": parameters.unwrap_or_else(|| Value::Object(Map::new())),
        "name": field(metadata, "name")?,
    }))
}

fn stack_problem(
    problem_id: &str,
    directory: &Path,
    source: &Snapshot,
    features: &Features,
) -> Result<Problem> {
    let metadata = read_metadata(directory)?;
    let template = directory.join(field(&metadata, "cfnTemplate")?);
    let mut definition = stack_body(problem_id.to_owned(), &template, &metadata)?;
    // On AWS itself participants open the page at its own address.
    let reviewed = REVIEWED.iter().filter(|_| !features.amazon);
    let page = reviewed
        .filter(|entry| entry.problem_id == problem_id)
        .find_map(|entry| entry.page);
    insert_some(&mut definition, "webOutputKey", page);
    if problem_id == "hello-world" {
        definition.insert("scoreFloor".into(), 0.into());
    }
    describe(&mut definition, &metadata, source)?;
    add_scoring(&mut definition, problem_id, &metadata)?;
    problem(
        problem_id,
        directory,
        &metadata,
        Runtime::Cloudformation,
        definition,
    )
}

/// A problem that runs in clouds other than AWS, or in several at once.
fn clouds_problem(
    problem_id: &str,
    directory: &Path,
    source: &Snapshot,
    places: &[RuntimeTarget],
) -> Result<Problem> {
    let metadata = read_metadata(directory)?;
    let mut definition = tenkacloud_core::object!({
        "kind": "cloud",
        "problemId": problem_id,
        "name": field(&metadata, "name")?,
    });
    describe(&mut definition, &metadata, source)?;
    add_scoring(&mut definition, problem_id, &metadata)?;
    let scoring = definition.get("scoring").cloned().unwrap_or_default();
    let composite = places.len() > 1;
    match scoring["kind"].as_str() {
        Some("composite-probe") if composite => {}
        Some(kind @ ("composite-probe" | "attack-detection")) => {
            fail!("its scoring ({kind}) does not fit the place that it runs in")
        }
        Some(kind) if composite => {
            fail!("its scoring ({kind}) names no target of a composite problem")
        }
        _ => {}
    }
    let probed = scoring["targets"].as_array().into_iter().flatten();
    for probed in probed {
        let id = probed["targetId"].as_str();
        if !places.iter().any(|place| place.id.as_deref() == id) {
            fail!(
                "its scoring names an unknown target: {}",
                probed["targetId"]
            );
        }
    }
    // Whoever sees the outputs of a target never sees an answer among them.
    let flags = scoring["flags"].as_array().into_iter().flatten();
    let answers = flags.map(|flag| &flag["flagOutputKey"]);
    let answers = answers.chain(definition.get("flagOutputKey"));
    let answers: Vec<&str> = answers.filter_map(Value::as_str).collect();
    let targets = places.iter().map(|place| {
        let id = place.id.clone().unwrap_or_else(|| place.provider.clone());
        let body = if place.provider == AMAZON {
            let template = directory.join(&place.entry);
            let own = format!("{problem_id}-{id}");
            let mut stack = stack_body(own, &template, &metadata)?;
            if place.entry != USUAL_TEMPLATE {
                let declared = declared_parameters(&template)?;
                stack.insert("declaredParameters".into(), declared.into());
            }
            stack.insert("instructions".into(), "".into());
            stack.insert("scoring".into(), scoring.clone());
            Value::Object(stack)
        } else {
            targets::body(place, directory)?
        };
        Ok(Target {
            id,
            provider: place.provider.clone(),
            engine: place.engine.clone(),
            depends_on: place.depends_on.clone(),
            inputs: place.inputs.clone(),
            sensitive: place
                .sensitive
                .iter()
                .cloned()
                .chain(answers.iter().map(|&name| name.to_owned()))
                .collect(),
            body,
        })
    });
    let targets = targets.collect::<Result<Vec<Target>>>()?;
    definition.insert("targets".into(), serde_json::to_value(targets)?);
    problem(problem_id, directory, &metadata, Runtime::Cloud, definition)
}

/// What participants and organizers read of a problem, wherever it runs.
fn describe(
    definition: &mut Map<String, Value>,
    metadata: &Map<String, Value>,
    source: &Snapshot,
) -> Result<()> {
    let list = |name: &str| {
        let value = metadata.get(name).filter(|value| !value.is_null());
        value.cloned().unwrap_or_else(|| Value::Array(Vec::new()))
    };
    definition.insert("source".into(), serde_json::to_value(&source.revision)?);
    let authors = project_problem_authors(metadata.get("authors"));
    insert_some(definition, "authors", authors);
    definition.insert(
        "instructions".into(),
        field(metadata, "instructions")?.into(),
    );
    // Picked, not filtered: the author-only description never reaches participants.
    let mut translated = Map::new();
    if let Some(english) = english(metadata) {
        insert_some(&mut translated, "name", text(english.get("name")));
        let instructions = text(english.get("instructions"));
        insert_some(&mut translated, "instructions", instructions);
        insert_some(&mut translated, "writeup", text(english.get("writeup")));
    }
    if !translated.is_empty() {
        definition.insert("english".into(), Value::Object(translated));
    }
    insert_some(definition, "writeup", text(metadata.get("writeup")));
    definition.insert("disruptions".into(), list("disruptions"));
    definition.insert("phases".into(), list("phases"));
    Ok(())
}

fn problem(
    problem_id: &str,
    directory: &Path,
    metadata: &Map<String, Value>,
    runtime: Runtime,
    definition: Map<String, Value>,
) -> Result<Problem> {
    let definition = Value::Object(definition).to_string();
    let problem = Problem {
        problem_id: problem_id.to_owned(),
        name: field(metadata, "name")?.to_owned(),
        public_catalog: Some(public_catalog_entry(metadata, directory)?),
        skill_catalog: skill_catalog(metadata, &definition)?,
        organizer_content: organizer_problem_content(metadata),
        organizer_metadata: Some(public_metadata(metadata, directory)?.into()),
        runtime: Some(runtime),
        definition: definition.into(),
        extra: Map::new(),
    };
    // An event reads them with every score, so what it could not read is not offered.
    declared_disruptions(&problem)?;
    Ok(problem)
}

/// What a host can offer of the selected catalogs.
#[derive(Default)]
pub struct StackOffer {
    pub problems: Vec<Problem>,
    /// Problems for a cloud that it cannot run, and why.
    pub left_out: Vec<(String, String)>,
}

/// Where a problem of a catalog runs that needs a cloud.
enum Place {
    Stack,
    Clouds(Vec<RuntimeTarget>),
}

/// Where this host can run a problem, or why it cannot. `None` stands for problems that need no
/// cloud.
fn place(
    problem_id: &str,
    metadata: &Map<String, Value>,
    features: &Features,
) -> Option<Result<Place>> {
    let runtime = metadata.get("runtime").unwrap_or(&Value::Null);
    let provider = runtime["provider"].as_str();
    let composite = runtime["kind"] == "composite";
    let stack = metadata.get("cfnTemplate").is_some_and(Value::is_string);
    let amazon = !composite && matches!(provider, None | Some(AMAZON));
    let other = composite || matches!(provider, Some("gcp" | "azure" | "sakura"));
    // A coordination Battle keeps no stack of its own.
    if !(other || (amazon && stack && features.amazon)) || is_reviewed_battle(problem_id) {
        return None;
    }
    let checked = || {
        if metadata.get("id").and_then(Value::as_str) != Some(problem_id) {
            fail!("its id is not the name of its directory");
        }
        if amazon {
            if metadata.contains_key("interTeamCoordination") && !shares_a_plugin(problem_id) {
                fail!("the part that its teams share runs code of its own, which nobody reviewed");
            }
            return Ok(Place::Stack);
        }
        let targets = runtime_targets(metadata).map_err(Fault::internal)?;
        let mut others: Vec<&str> = targets.iter().map(|each| &*each.provider).collect();
        others.retain(|provider| *provider != AMAZON);
        if !features.other_clouds && !others.is_empty() {
            fail!(
                "it also deploys to clouds that this host does not operate: {}",
                others.join(", ")
            );
        }
        // Google Cloud, too, trusts the operator's AWS identity.
        let needs_amazon = |each: &RuntimeTarget| matches!(&*each.provider, AMAZON | "gcp");
        if !features.amazon && targets.iter().any(needs_amazon) {
            fail!("it needs the operator's AWS account");
        }
        let mut disruptions = ["disruptions", "interTeamCoordination"].iter();
        let declared = |name: &&&str| match metadata.get(**name) {
            None | Some(Value::Null) => false,
            Some(Value::Array(list)) => !list.is_empty(),
            Some(_) => true,
        };
        if let Some(name) = disruptions.find(declared) {
            fail!("it declares {name}, which only a problem in one AWS stack can have");
        }
        Ok(Place::Clouds(targets))
    };
    Some(checked())
}

/// Why a host with nothing but a Simulator does not have a problem.
fn needs(place: &str) -> String {
    format!("it needs {place}, which a shared service can use (tenkacloud cloud)")
}

impl StackOffer {
    /// What a host without a Simulator has: nothing, but its organizers read why.
    pub fn without_simulator(snapshots: &[Snapshot]) -> Result<Self> {
        const REASON: &str = "it needs the Simulator, which this host runs without";
        let mut offer = stack_offer(snapshots, &Features::default())?;
        let ready = std::mem::take(&mut offer.problems).into_iter();
        offer
            .left_out
            .extend(ready.map(|problem| (problem.problem_id, String::new())));
        for (problem_id, reason) in &mut offer.left_out {
            if REVIEWED.iter().any(|entry| entry.problem_id == problem_id) {
                *reason = REASON.into();
            }
        }
        Ok(offer)
    }
    /// What organizers read about the problems they do not find.
    pub fn notices(&self) -> impl Iterator<Item = String> {
        let left_out = self.left_out.iter();
        left_out.map(|(problem_id, reason)| format!("Not offered: {problem_id}, because {reason}."))
    }
}

/// The problems of the selected catalogs that need a cloud: on AWS all of them, on a Simulator
/// those that were rehearsed on it, and in other clouds those of a host that operates them.
pub fn stack_offer(snapshots: &[Snapshot], features: &Features) -> Result<StackOffer> {
    let mut offer = StackOffer::default();
    let simulated = !features.amazon && !features.other_clouds;
    let everything = Features {
        amazon: true,
        other_clouds: true,
        ..Features::default()
    };
    let asked = if simulated { &everything } else { features };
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
        for directory in problem_directories(&source.problem_root)? {
            let name = directory.file_name().and_then(|name| name.to_str());
            let Some(problem_id) = name.filter(|name| !reviewed.contains(name)) else {
                continue;
            };
            if !directory.join("metadata.json").exists() {
                continue;
            }
            let Some(place) = place(problem_id, &read_metadata(&directory)?, asked) else {
                continue;
            };
            let problem = place.and_then(|place| match place {
                Place::Stack => stack_problem(problem_id, &directory, source, asked),
                // The tools that check their files are only needed where they are deployed.
                Place::Clouds(_) if simulated => Err(Fault::internal(needs("other clouds"))),
                Place::Clouds(targets) => clouds_problem(problem_id, &directory, source, &targets),
            });
            match problem {
                Ok(_) if simulated => {
                    let reviewed = REVIEWED.iter().find(|entry| entry.problem_id == problem_id);
                    let reason = reviewed.and_then(|entry| entry.lacks(features));
                    let reason = reason.unwrap_or_else(|| needs("AWS"));
                    offer.left_out.push((problem_id.into(), reason));
                }
                Ok(problem) => offer.problems.push(problem),
                Err(reason) => offer.left_out.push((problem_id.into(), reason.to_string())),
            }
        }
    }
    Ok(offer)
}
