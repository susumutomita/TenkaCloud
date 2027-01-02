//! Turns the problems of the selected catalogs that need a cloud into the definitions events pin.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    RuntimeTarget, Snapshot, plays_without_a_stack, plugin, problem_directories,
    public_catalog_entry, public_metadata, read_metadata, runtime_targets, skill_catalog,
};
use tenkacloud_core::cloud::EndpointSlot;
use tenkacloud_core::clouds::{AMAZON, Target};
use tenkacloud_core::disruption_catalog::declared_disruptions;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{Num, insert_some, sha256_hex};
use tenkacloud_core::model::{
    LeftOut, Problem, Runtime, organizer_problem_content, project_problem_authors,
};
use tenkacloud_core::presentation::{
    english, hint_reveal, hint_translations, hints, non_negative, required, text,
};
use tenkacloud_core::scoring::{UPTIME_KINDS, UptimeScoring, uptime_definition};
use tenkacloud_core::{bail, fail};
use tenkacloud_files::io_fault;
use tenkacloud_yaml::{document, section_keys};

use crate::definition::{Features, StackDefinition};
use crate::exercise::Flag;
use crate::local::targets;
use crate::participant::VIEWER_ROLE;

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
    metadata: &Map<String, Value>,
) -> Result<()> {
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    let output = required(scoring.get("flagOutputKey"), "scoring.flagOutputKey")?;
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

/// How CloudFormation takes a template that is part of the request.
const TEMPLATE_BYTES: usize = 51_200;

fn add_scoring(definition: &mut Map<String, Value>, metadata: &Map<String, Value>) -> Result<()> {
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    match scoring["kind"].as_str() {
        Some("flag") => add_flag_scoring(definition, metadata)?,
        Some("multi-flag") => add_multi_flag_scoring(definition, scoring)?,
        Some(kind) if UPTIME_KINDS.contains(&kind) => {
            return add_battle_scoring(definition, metadata);
        }
        Some(kind) => fail!("its scoring ({kind}) is not supported"),
        None => fail!("it declares no scoring"),
    }
    Ok(())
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
    template: &str,
    metadata: &Map<String, Value>,
) -> Result<Map<String, Value>> {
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

/// The output with the address of the team's own machine.
const HOST: &str = "Ec2HostHint";

/// Whether the points of a Battle depend on two services on the machine of its stack, at the ports
/// that `core/src/uptime.rs` looks at. Such a Battle also knows whose machine is whose.
fn is_about_a_machine(metadata: &Map<String, Value>, outputs: &Map<String, Value>) -> bool {
    let named = |value: Option<&Value>, name: &str| -> Vec<(String, String)> {
        let entries = value.and_then(Value::as_array).into_iter().flatten();
        let text = |entry: &Value, name: &str| entry[name].as_str().unwrap_or_default().to_owned();
        entries
            .map(|entry| (text(entry, "slot"), text(entry, name)))
            .collect()
    };
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    let both = |[frontend, api]: [&str; 2]| {
        [("frontend", frontend), ("api", api)].map(|(slot, text)| (slot.into(), text.into()))
    };
    let slots: Vec<String> = named(metadata.get("endpoints"), "slot")
        .into_iter()
        .map(|(slot, _)| slot)
        .collect();
    outputs.contains_key(HOST)
        && outputs.contains_key("InstanceId")
        && scoring["kind"] == "uptime-flat"
        && slots == ["frontend", "api"]
        && named(scoring.get("endpoints"), "path") == both(["/", "/healthz"])
}

/// The output with the address of a page that the stack serves through API Gateway.
fn page(outputs: &Map<String, Value>) -> Option<&str> {
    let served = |output: &Value| output["Value"].to_string().contains(".execute-api.");
    let found = outputs.iter().find(|(_, output)| served(output));
    found.map(|(name, _)| name.as_str())
}

/// The rules that teams share beside their stacks, with the problem itself.
fn add_plugin(
    definition: &mut Map<String, Value>,
    metadata: &Map<String, Value>,
    directory: &Path,
    source: &Snapshot,
) -> Result<()> {
    if plugin(metadata).is_none() {
        return Ok(());
    }
    let script = read(&source.rules(directory)?)?;
    definition.insert("digest".into(), sha256_hex(&script).into());
    definition.insert("bundle".into(), script.into());
    Ok(())
}

/// The services that participants of a stack may use with their own keys, from the actions that
/// its role for them names.
fn participant_services(role: &Value) -> Vec<&str> {
    /// A shell in the browser that only the console of AWS itself has, beside every service.
    const SHELL: &str = "cloudshell";
    fn actions<'a>(value: &'a Value, named: bool, found: &mut Vec<&'a str>) {
        match value {
            Value::String(action) if named => found.extend(action.split_once(':').map(|it| it.0)),
            Value::Array(list) => list.iter().for_each(|each| actions(each, named, found)),
            Value::Object(fields) => {
                for (name, value) in fields {
                    actions(value, name == "Action", found);
                }
            }
            _ => {}
        }
    }
    let mut services = Vec::new();
    actions(role, false, &mut services);
    services.retain(|service| *service != SHELL);
    services.sort_unstable();
    services.dedup();
    services
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
enum Environment {
    Aws,
    Simulator,
}

/// Append only the selected public note before the event pins the participant text.
/// Never interpret headings, commands, or code blocks in the common Markdown.
fn stack_instructions(texts: &mut Map<String, Value>, amazon: bool) -> Result<()> {
    let Some(notes) = texts.remove("environmentInstructions") else {
        return Ok(());
    };
    let notes: HashMap<Environment, String> = serde_json::from_value(notes).map_err(|_| {
        Fault::internal("environmentInstructions accepts text under simulator and aws")
    })?;
    if notes.is_empty() || notes.values().any(|note| note.trim().is_empty()) {
        fail!("environmentInstructions needs at least one note and no blank values");
    }
    let common = required(texts.get("instructions"), "instructions")?;
    let selected = if amazon {
        Environment::Aws
    } else {
        Environment::Simulator
    };
    if let Some(note) = notes.get(&selected) {
        let combined = format!("{common}\n\n{note}");
        texts.insert("instructions".into(), Value::String(combined));
    }
    Ok(())
}

fn stack_problem(
    problem_id: &str,
    directory: &Path,
    source: &Snapshot,
    features: &Features,
) -> Result<Problem> {
    let mut metadata = read_metadata(directory)?;
    stack_instructions(&mut metadata, features.amazon)?;
    if let Some(english) = metadata
        .get_mut("i18n")
        .and_then(|t| t.get_mut("en"))
        .and_then(Value::as_object_mut)
    {
        stack_instructions(english, features.amazon)?;
    }
    let template = read(&directory.join(field(&metadata, "cfnTemplate")?))?;
    let mut definition = stack_body(problem_id.to_owned(), &template, &metadata)?;
    let stack = document(&template)?;
    let nothing = Map::new();
    let section = |name: &str| stack[name].as_object().unwrap_or(&nothing);
    let mut kinds: Vec<&str> = section("Resources")
        .values()
        .filter_map(|resource| resource["Type"].as_str())
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    definition.insert("resourceTypes".into(), kinds.into());
    let role = section("Resources").get(VIEWER_ROLE);
    let services = participant_services(role.unwrap_or(&Value::Null));
    definition.insert("participantServices".into(), services.into());
    let outputs = section("Outputs");
    // On AWS itself participants open the page at its own address.
    let page = page(outputs).filter(|_| !features.amazon);
    insert_some(&mut definition, "webOutputKey", page);
    describe(&mut definition, &metadata, source)?;
    add_scoring(&mut definition, &metadata)?;
    if is_about_a_machine(&metadata, outputs) {
        definition.insert("hostHintOutputKey".into(), HOST.into());
    }
    add_plugin(&mut definition, &metadata, directory, source)?;
    let stack = StackDefinition::parse(&Value::Object(definition.clone()).to_string())?;
    stack.runs_on(features)?;
    let runtime = Runtime::Cloudformation;
    problem(
        problem_id, directory, source, &metadata, runtime, definition,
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
    add_scoring(&mut definition, &metadata)?;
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
            let mut stack = stack_body(own, &read(&template)?, &metadata)?;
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
    let runtime = Runtime::Cloud;
    problem(
        problem_id, directory, source, &metadata, runtime, definition,
    )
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
    source: &Snapshot,
    metadata: &Map<String, Value>,
    runtime: Runtime,
    definition: Map<String, Value>,
) -> Result<Problem> {
    let definition = Value::Object(definition).to_string();
    let shown = source.shown(directory);
    let problem = Problem {
        problem_id: problem_id.to_owned(),
        name: field(metadata, "name")?.to_owned(),
        public_catalog: Some(public_catalog_entry(metadata, &shown)),
        skill_catalog: skill_catalog(metadata, &definition)?,
        organizer_content: organizer_problem_content(metadata),
        organizer_metadata: Some(public_metadata(metadata, &shown).into()),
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
    pub left_out: Vec<LeftOut>,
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
    if !(other || (amazon && stack)) || plays_without_a_stack(metadata) {
        return None;
    }
    let checked = || {
        if metadata.get("id").and_then(Value::as_str) != Some(problem_id) {
            fail!("its id is not the name of its directory");
        }
        if amazon {
            return Ok(Place::Stack);
        }
        let targets = runtime_targets(metadata).map_err(Fault::internal)?;
        let mut others: Vec<&str> = targets.iter().map(|each| &*each.provider).collect();
        others.retain(|provider| *provider != AMAZON);
        if !features.other_clouds && !others.is_empty() {
            let others = others.join(", ");
            bail!(409, "clouds" => "it also deploys to clouds that this host does not operate: {others}");
        }
        // Google Cloud, too, trusts the operator's AWS identity.
        let needs_amazon = |each: &RuntimeTarget| matches!(&*each.provider, AMAZON | "gcp");
        if !features.amazon && targets.iter().any(needs_amazon) {
            bail!(409, "amazon" => "it needs the operator's AWS account");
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

/// Return only local AWS stacks, before deciding which child processes to start.
pub fn stack_directories(snapshots: &[Snapshot]) -> Result<Vec<std::path::PathBuf>> {
    let mut stacks = Vec::new();
    for source in snapshots {
        for directory in problem_directories(&source.problem_root)? {
            if !directory.join("metadata.json").exists() {
                continue;
            }
            let id = directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if matches!(
                place(id, &read_metadata(&directory)?, &Features::default()),
                Some(Ok(Place::Stack))
            ) {
                stacks.push(directory);
            }
        }
    }
    Ok(stacks)
}

/// The problems of the selected catalogs that need a cloud: on AWS all of them, on a Simulator
/// those whose stack it can create, and in other clouds those of a host that operates them.
pub fn stack_offer(snapshots: &[Snapshot], features: &Features) -> Result<StackOffer> {
    stack_offer_where(snapshots, features, |_| true)
}

/// During inspection, skip only directories that failed the structural checks.
pub fn stack_offer_where(
    snapshots: &[Snapshot],
    features: &Features,
    include: impl Fn(&Path) -> bool,
) -> Result<StackOffer> {
    let mut offer = StackOffer::default();
    // What is wrong with a problem is said before what this host lacks for it.
    let simulated = !features.amazon && !features.other_clouds;
    let everything = Features {
        amazon: true,
        other_clouds: true,
        ..Features::default()
    };
    let asked = if simulated { &everything } else { features };
    for source in snapshots {
        for directory in problem_directories(&source.problem_root)? {
            if !include(&directory) || !directory.join("metadata.json").exists() {
                continue;
            }
            let name = directory.file_name().and_then(|name| name.to_str());
            let problem_id = name.unwrap_or_default();
            let Some(place) = place(problem_id, &read_metadata(&directory)?, asked) else {
                continue;
            };
            let problem = place.and_then(|place| match place {
                Place::Stack => stack_problem(problem_id, &directory, source, features),
                // The tools that check their files are only needed where they are deployed.
                Place::Clouds(_) if simulated => {
                    bail!(409, "clouds" => "it needs other clouds, which a shared service can use (tenkacloud cloud)")
                }
                Place::Clouds(targets) => clouds_problem(problem_id, &directory, source, &targets),
            });
            match problem {
                Ok(problem) => offer.problems.push(problem),
                Err(reason) => offer.left_out.push(LeftOut::new(problem_id, &reason)),
            }
        }
    }
    Ok(offer)
}

#[cfg(test)]
mod instruction_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_text_is_preserved_even_if_it_resembles_old_environment_labels() {
        for common in [
            "On AWS, use this example.\n",
            "**AWS で動いているとき**\n\n```\nAWS では、example\n```",
            "**If the problem runs on AWS**\n\nShared example.",
        ] {
            for amazon in [true, false] {
                let mut input = tenkacloud_core::object!({"instructions":common});
                stack_instructions(&mut input, amazon).expect("valid note");
                assert_eq!(input["instructions"], common);
                input.insert("environmentInstructions".into(), json!({"aws":"AWS note."}));
                stack_instructions(&mut input, amazon).expect("valid note");
                let extra = if amazon { "\n\nAWS note." } else { "" };
                assert_eq!(input["instructions"], format!("{common}{extra}"));
                assert!(!input.contains_key("environmentInstructions"));
            }
        }
    }

    #[test]
    fn malformed_instructions_are_reported_even_for_the_other_environment() {
        for notes in [
            json!({}),
            json!({"simulator":false}),
            json!({"aws":" "}),
            json!({"unknown":"note"}),
        ] {
            let mut input =
                tenkacloud_core::object!({"instructions":"common","environmentInstructions":notes});
            assert!(stack_instructions(&mut input, false).is_err());
        }
    }
}
