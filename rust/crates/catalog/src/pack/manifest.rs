//! `tenkacloud-pack.json`: inert data without credentials, remote URLs or scripts.

use std::collections::HashSet;

use serde_json::{Map, Value};
use tenkacloud_core::js;

use super::semver;
use crate::source::pattern;

const PROVIDERS: [&str; 5] = ["aws", "gcp", "azure", "sakura", "docker"];
/// Real versions and ranges are far shorter; this only bounds hostile input.
const MAX_VERSION_LENGTH: usize = 256;

/// Takes the path of a member and what is wrong with it.
type Report<'a> = &'a mut dyn FnMut(&str, String);
type Rule = fn(&str) -> bool;

#[derive(Debug)]
pub(super) struct Manifest {
    pub id: String,
    pub version: String,
    pub core: String,
    pub problems_root: String,
    runtimes: Vec<(String, String)>,
}

impl Manifest {
    pub fn declares(&self, provider: &str, engine: &str) -> bool {
        let mut runtimes = self.runtimes.iter();
        runtimes.any(|(known, with)| known == provider && with == engine)
    }
}

/// `None` once anything was reported.
pub(super) fn parse(value: &Value, report: Report) -> Option<Manifest> {
    let mut valid = true;
    let manifest = check(value, &mut |path, message| {
        valid = false;
        report(path, message);
    });
    manifest.filter(|_| valid)
}

fn check(value: &Value, report: Report) -> Option<Manifest> {
    let keys = [
        "schemaVersion",
        "id",
        "version",
        "core",
        "title",
        "description",
        "license",
        "problemsRoot",
        "requiredRuntimes",
        "dependencies",
    ];
    let manifest = record(value, &keys, "", report)?;
    if manifest.get("schemaVersion").and_then(Value::as_f64) != Some(1.0) {
        report("schemaVersion", "schemaVersion must be 1".to_owned());
    }
    let rules: [(&str, Rule, &str); 7] = [
        ("id", is_id, "in reverse-DNS style, in lowercase"),
        ("version", is_version, "a valid SemVer"),
        ("core", is_range, "a valid SemVer range"),
        ("title", is_filled, "a non-empty string"),
        ("description", is_filled, "a non-empty string"),
        ("license", is_filled, "a non-empty string"),
        (
            "problemsRoot",
            is_relative,
            "a relative path without '..' or an absolute root",
        ),
    ];
    for (key, valid, rule) in rules {
        if !valid(text(manifest, key)) {
            report(key, format!("{key} must be {rule}"));
        }
    }

    let mut runtimes = Vec::new();
    for (path, value) in list(manifest.get("requiredRuntimes"), "requiredRuntimes", report) {
        let Some(runtime) = record(value, &["provider", "engine"], &path, report) else {
            continue;
        };
        let (provider, engine) = (text(runtime, "provider"), text(runtime, "engine"));
        if !PROVIDERS.contains(&provider) {
            let message = format!("provider must be one of {}", PROVIDERS.join(", "));
            report(&format!("{path}.provider"), message);
        }
        if engine.is_empty() {
            let message = "engine must be a non-empty string".to_owned();
            report(&format!("{path}.engine"), message);
        }
        runtimes.push((provider.to_owned(), engine.to_owned()));
    }
    if manifest.contains_key("dependencies") {
        let mut seen = HashSet::new();
        for (path, value) in list(manifest.get("dependencies"), "dependencies", report) {
            let Some(dependency) = record(value, &["id", "range"], &path, report) else {
                continue;
            };
            let id = text(dependency, "id");
            if !is_id(id) {
                let message = "a dependency's id must be in reverse-DNS style, in lowercase";
                report(&format!("{path}.id"), message.to_owned());
            } else if !seen.insert(id) {
                report(
                    &format!("{path}.id"),
                    format!("duplicate dependency '{id}'"),
                );
            }
            if !is_range(text(dependency, "range")) {
                let message = "a dependency's range must be a valid SemVer range".to_owned();
                report(&format!("{path}.range"), message);
            }
        }
    }
    Some(Manifest {
        id: text(manifest, "id").to_owned(),
        version: text(manifest, "version").to_owned(),
        core: text(manifest, "core").to_owned(),
        problems_root: text(manifest, "problemsRoot").to_owned(),
        runtimes,
    })
}

/// An object, whose unknown members are reported.
fn record<'a>(
    value: &'a Value,
    keys: &[&str],
    path: &str,
    report: Report,
) -> Option<&'a Map<String, Value>> {
    let Value::Object(record) = value else {
        report(path, "must be a JSON object".to_owned());
        return None;
    };
    for key in record.keys().filter(|key| !keys.contains(&key.as_str())) {
        let path = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        report(&path, format!("unknown field '{key}' is not allowed"));
    }
    Some(record)
}

/// The entries of an array with their paths.
fn list<'a>(value: Option<&'a Value>, key: &str, report: Report) -> Vec<(String, &'a Value)> {
    let Some(Value::Array(items)) = value else {
        report(key, format!("{key} must be an array"));
        return Vec::new();
    };
    let items = items.iter().enumerate();
    items
        .map(|(index, item)| (format!("{key}[{index}]"), item))
        .collect()
}

fn text<'a>(record: &'a Map<String, Value>, key: &str) -> &'a str {
    record.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn is_filled(value: &str) -> bool {
    !value.is_empty()
}

fn is_id(value: &str) -> bool {
    pattern(r"^[a-z0-9]+(?:-[a-z0-9]+)*(?:\.[a-z0-9]+(?:-[a-z0-9]+)*)+$")
        .is_ok_and(|id| id.is_match(value))
}

fn is_version(value: &str) -> bool {
    js::length(value) <= MAX_VERSION_LENGTH && semver::is_exact(value)
}

fn is_range(value: &str) -> bool {
    js::length(value) <= MAX_VERSION_LENGTH && semver::is_range(value)
}

fn is_relative(value: &str) -> bool {
    let drive = matches!(value.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    !value.is_empty()
        && !value.starts_with(['/', '\\'])
        && !drive
        && !value.split(['/', '\\']).any(|segment| segment == "..")
}
