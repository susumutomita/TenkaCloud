//! Where a problem runs: one provider, or a composite graph of two or more targets.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value};

type Record = Map<String, Value>;
type Checked<T> = std::result::Result<T, String>;

/// One place that a problem is deployed to.
#[derive(Debug, Clone, Default)]
pub struct Target {
    /// What the other targets of a composite problem call it; `None` for the only one.
    pub id: Option<String>,
    pub provider: String,
    pub engine: String,
    /// Relative to the directory of the problem.
    pub entry: String,
    pub depends_on: Vec<String>,
    pub inputs: Record,
    /// Declared outputs that are secrets.
    pub sensitive: Vec<String>,
}

/// Every deployment target of a problem, or the first reason its runtime is invalid.
pub fn targets(metadata: &Record) -> Checked<Vec<Target>> {
    match metadata.get("runtime") {
        None | Some(Value::Null) => {
            let template = metadata.get("cfnTemplate").and_then(Value::as_str);
            Ok(vec![Target {
                provider: "aws".to_owned(),
                engine: "cloudformation".to_owned(),
                entry: template.unwrap_or("template.yaml").to_owned(),
                ..Target::default()
            }])
        }
        Some(Value::Object(runtime)) if text(runtime, "kind") == Some("composite") => {
            composite(runtime)
        }
        Some(Value::Object(runtime)) => target(runtime).map(|target| vec![target]),
        Some(_) => Err("runtime must be an object".to_owned()),
    }
}

fn target(runtime: &Record) -> Checked<Target> {
    let field = |key: &str| {
        let value = text(runtime, key).map(str::to_owned);
        value.ok_or_else(|| format!("runtime {key} must be a string"))
    };
    Ok(Target {
        provider: field("provider")?,
        engine: field("engine")?,
        entry: field("entry")?,
        ..Target::default()
    })
}

fn composite(runtime: &Record) -> Checked<Vec<Target>> {
    let targets = runtime.get("targets").and_then(Value::as_array);
    let targets = targets.filter(|targets| targets.len() >= 2);
    let targets = targets.ok_or("composite runtime requires at least 2 targets")?;
    let mut graph = BTreeMap::new();
    let mut result = Vec::new();
    for value in targets {
        let record = value.as_object().ok_or("target must be an object")?;
        let id = target_id(record.get("id")).ok_or("target id is invalid")?;
        if graph.insert(id, record).is_some() {
            return Err(format!("duplicate target id {id}"));
        }
        if record.contains_key("kind") || record.contains_key("targets") {
            return Err("nested composite targets are not allowed".to_owned());
        }
        let mut target = target(record)?;
        if target.provider.is_empty() || target.engine.is_empty() || target.entry.is_empty() {
            return Err("provider, engine and entry must not be empty".to_owned());
        }
        if target.engine == "cloudformation" && !is_template_entry(&target.entry) {
            return Err("entry must be a template file inside the problem directory".to_owned());
        }
        target.id = Some(id.to_owned());
        target.sensitive = sensitive_outputs(record)?;
        result.push(target);
    }
    for (id, record) in &graph {
        let dependencies = dependencies(record)?;
        if dependencies
            .iter()
            .any(|name| name == id || !graph.contains_key(name))
        {
            return Err(format!("{id} depends on itself or an unknown target"));
        }
        check_inputs(record, &dependencies, &graph)?;
        let own = result.iter_mut();
        for target in own.filter(|target| target.id.as_deref() == Some(id)) {
            target.depends_on = dependencies.iter().map(|id| (*id).to_owned()).collect();
            let inputs = members(record, "inputs")?.into_iter();
            target.inputs = inputs
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
        }
    }
    check_acyclic(&graph)?;
    Ok(result)
}

/// A relative path without hidden or parent directories.
fn is_template_entry(entry: &str) -> bool {
    let plain = |part: &str| {
        let word = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
        let mut bytes = part.bytes();
        bytes.next().is_some_and(word) && bytes.all(|byte| word(byte) || byte == b'.')
    };
    let stem = entry.rsplit_once('.');
    stem.is_some_and(|(stem, kind)| {
        matches!(kind, "yaml" | "yml" | "json") && stem.split('/').all(plain)
    })
}

fn dependencies(record: &Record) -> Checked<Vec<&str>> {
    let Some(value) = record.get("dependsOn") else {
        return Ok(Vec::new());
    };
    let names = value.as_array().ok_or("dependsOn must be an array")?;
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for name in names {
        let name = target_id(Some(name)).filter(|name| seen.insert(*name));
        result.push(name.ok_or("dependsOn must list distinct target ids")?);
    }
    Ok(result)
}

fn sensitive_outputs(record: &Record) -> Checked<Vec<String>> {
    let mut sensitive = Vec::new();
    for (name, declaration) in members(record, "outputs")? {
        let sensitivity = declaration
            .as_object()
            .and_then(|value| text(value, "sensitivity"));
        if !is_output_name(name) || !matches!(sensitivity, Some("public" | "sensitive")) {
            return Err(format!("output {name} is invalid"));
        }
        if sensitivity == Some("sensitive") {
            sensitive.push(name.clone());
        }
    }
    Ok(sensitive)
}

/// An input may only read a declared output of a declared dependency, and must say so
/// explicitly when that output is sensitive.
fn check_inputs(
    record: &Record,
    dependencies: &[&str],
    graph: &BTreeMap<&str, &Record>,
) -> Checked<()> {
    let provider = text(record, "provider").unwrap_or_default();
    for (parameter, binding) in members(record, "inputs")? {
        let invalid = |reason: &str| Err(format!("input {parameter} {reason}"));
        let is_reserved = reserved(provider).contains(&parameter.as_str());
        if !is_parameter_name(provider, parameter) || is_reserved {
            return invalid("has an invalid or reserved name");
        }
        let Some(binding) = binding.as_object() else {
            return invalid("must be an object");
        };
        let from = target_id(binding.get("fromTarget"));
        let output = text(binding, "output").filter(|name| is_output_name(name));
        let (Some(from), Some(output)) = (from, output) else {
            return invalid("must name a target and output");
        };
        if !dependencies.contains(&from) {
            return invalid("reads a target that is not in dependsOn");
        }
        let outputs = graph.get(from).and_then(|target| target.get("outputs"));
        let declared = outputs.and_then(|outputs| outputs.get(output)?.as_object());
        let Some(declared) = declared else {
            return invalid("reads an output that is not declared");
        };
        let allowed = match binding.get("allowSensitive") {
            None => false,
            Some(Value::Bool(allowed)) => *allowed,
            Some(_) => return invalid("has a non-boolean allowSensitive"),
        };
        if text(declared, "sensitivity") == Some("sensitive") && !allowed {
            return invalid("reads a sensitive output without allowSensitive");
        }
    }
    Ok(())
}

/// Repeatedly removes targets whose dependencies are all gone; what remains is a cycle.
fn check_acyclic(graph: &BTreeMap<&str, &Record>) -> Checked<()> {
    let mut remaining: Vec<(&str, Vec<&str>)> = Vec::new();
    for (id, record) in graph {
        remaining.push((id, dependencies(record)?));
    }
    while !remaining.is_empty() {
        let ids: Vec<&str> = remaining.iter().map(|(id, _)| *id).collect();
        remaining.retain(|(_, needs)| needs.iter().any(|need| ids.contains(need)));
        if remaining.len() == ids.len() {
            return Err("dependsOn contains a cycle".to_owned());
        }
    }
    Ok(())
}

fn members<'a>(record: &'a Record, key: &str) -> Checked<Vec<(&'a String, &'a Value)>> {
    match record.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Object(value)) => Ok(value.iter().collect()),
        Some(_) => Err(format!("{key} must be an object")),
    }
}

fn text<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record.get(key)?.as_str()
}

fn target_id(value: Option<&Value>) -> Option<&str> {
    let head = |byte: u8| byte.is_ascii_lowercase();
    let tail = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-');
    value?.as_str().filter(|id| is_name(id, 32, head, tail))
}

fn is_output_name(name: &str) -> bool {
    let head = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let tail = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
    is_name(name, 128, head, tail)
}

fn is_parameter_name(provider: &str, name: &str) -> bool {
    if provider == "aws" {
        let head = |byte: u8| byte.is_ascii_alphabetic();
        return is_name(name, 255, head, |byte| byte.is_ascii_alphanumeric());
    }
    let head = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let tail = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    is_name(name, 128, head, tail)
}

fn is_name(name: &str, limit: usize, head: fn(u8) -> bool, tail: fn(u8) -> bool) -> bool {
    let mut bytes = name.bytes();
    name.len() <= limit && bytes.next().is_some_and(head) && bytes.all(tail)
}

/// Names the platform sets itself on every deployment.
fn reserved(provider: &str) -> &'static [&'static str] {
    match provider {
        "aws" => &[
            "NamePrefix",
            "TenkaCloudAccountId",
            "ExternalId",
            "AllowedCidr",
        ],
        "gcp" => &[
            "tenkacloud_name_prefix",
            "tenkacloud_problem_id",
            "tenkacloud_team",
            "tenkacloud_challenge_payload_url",
        ],
        "azure" => &[
            "tenkacloudNamePrefix",
            "tenkacloudProblemId",
            "tenkacloudTeam",
            "tenkacloudChallengePayloadUrl",
        ],
        "sakura" => &[
            "TENKACLOUD_NAME_PREFIX",
            "TENKACLOUD_PROBLEM_ID",
            "TENKACLOUD_TEAM",
            "TENKACLOUD_CHALLENGE_PAYLOAD_URL",
        ],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(targets: &[Value]) -> Checked<Vec<Target>> {
        let metadata = json!({ "runtime": { "kind": "composite", "targets": targets } });
        super::targets(metadata.as_object().unwrap())
    }

    fn stack(id: usize, entry: &str) -> Value {
        json!({
            "id": format!("part-{id}"),
            "provider": "aws",
            "engine": "cloudformation",
            "entry": entry,
        })
    }

    #[test]
    fn a_composite_problem_can_have_any_number_of_targets_from_two() {
        assert!(read(&[stack(1, "template.yaml")]).is_err());
        let many: Vec<Value> = (1..=40).map(|id| stack(id, "parts/a.b/main.yml")).collect();
        assert_eq!(read(&many).unwrap().len(), 40);
    }

    #[test]
    fn a_stack_names_a_template_inside_the_problem() {
        for (entry, accepted) in [
            ("template.json", true),
            ("_parts/net-1.0.yaml", true),
            ("../template.yaml", false),
            ("/template.yaml", false),
            ("parts//a.yaml", false),
            (".hidden/a.yaml", false),
            ("a/.yaml", false),
            ("template.txt", false),
            ("template", false),
        ] {
            let read = read(&[stack(1, "template.yaml"), stack(2, entry)]);
            assert_eq!(read.is_ok(), accepted, "{entry}");
        }
    }
}
