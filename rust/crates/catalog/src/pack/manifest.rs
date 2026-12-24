//! `tenkacloud-pack.json`: inert data without credentials, remote URLs or scripts.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};

use super::semver;
use crate::digest::read_json;
use crate::source::pattern;

const PROVIDERS: [&str; 4] = ["aws", "gcp", "azure", "sakura"];
/// Real versions and ranges are far shorter; this only bounds hostile input.
const MAX_VERSION_LENGTH: usize = 256;

pub(super) struct Manifest {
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

pub(super) fn read(path: &Path) -> Result<Manifest> {
    parse(&read_json(path)?)
}

fn parse(value: &Value) -> Result<Manifest> {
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
    let manifest = record(value, &keys, "manifest")?;
    let mut problems = Vec::new();
    let mut require = |valid: bool, message: &str| {
        if !valid {
            problems.push(message.to_owned());
        }
    };
    let text = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let id = pattern(r"^[a-z0-9]+(?:-[a-z0-9]+)*(?:\.[a-z0-9]+(?:-[a-z0-9]+)*)+$")?;
    let range = |value: &str| js::length(value) <= MAX_VERSION_LENGTH && semver::is_range(value);
    let version = text("version");
    let schema = manifest.get("schemaVersion").and_then(Value::as_f64);
    require(schema == Some(1.0), "schemaVersion must be 1");
    require(
        id.is_match(text("id")),
        "id must be reverse-DNS style, lowercase",
    );
    require(
        js::length(version) <= MAX_VERSION_LENGTH && semver::is_exact(version),
        "version must be a valid SemVer",
    );
    require(range(text("core")), "core must be a valid SemVer range");
    for key in ["title", "description", "license"] {
        require(
            !text(key).is_empty(),
            &format!("{key} must be a non-empty string"),
        );
    }
    require(
        is_relative(text("problemsRoot")),
        "problemsRoot must be a relative path without '..' or an absolute root",
    );
    if !problems.is_empty() {
        fail!("Invalid pack manifest: {}", problems.join("; "));
    }

    let mut runtimes = Vec::new();
    for value in list(manifest.get("requiredRuntimes"), "requiredRuntimes")? {
        let runtime = record(value, &["provider", "engine"], "requiredRuntimes")?;
        let field = |key: &str| runtime.get(key).and_then(Value::as_str).unwrap_or_default();
        let (provider, engine) = (field("provider"), field("engine"));
        if !PROVIDERS.contains(&provider) || engine.is_empty() {
            fail!("Invalid pack manifest: requiredRuntimes has an unknown runtime");
        }
        runtimes.push((provider.to_owned(), engine.to_owned()));
    }
    let mut seen = HashSet::new();
    let dependencies = match manifest.get("dependencies") {
        None => &[],
        value => list(value, "dependencies")?,
    };
    for value in dependencies {
        let dependency = record(value, &["id", "range"], "dependencies")?;
        let field = |key: &str| {
            dependency
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        if !id.is_match(field("id")) || !range(field("range")) || !seen.insert(field("id")) {
            fail!("Invalid pack manifest: dependencies need unique ids and valid SemVer ranges");
        }
    }
    Ok(Manifest {
        core: text("core").to_owned(),
        problems_root: text("problemsRoot").to_owned(),
        runtimes,
    })
}

/// An object without unknown members.
fn record<'a>(value: &'a Value, keys: &[&str], label: &str) -> Result<&'a Map<String, Value>> {
    let Value::Object(record) = value else {
        fail!("Invalid pack manifest: {label} must be an object");
    };
    if let Some(key) = record.keys().find(|key| !keys.contains(&key.as_str())) {
        fail!("Invalid pack manifest: unknown field '{key}' is not allowed");
    }
    Ok(record)
}

fn list<'a>(value: Option<&'a Value>, label: &str) -> Result<&'a [Value]> {
    match value {
        Some(Value::Array(items)) => Ok(items),
        _ => fail!("Invalid pack manifest: {label} must be an array"),
    }
}

fn is_relative(value: &str) -> bool {
    let drive = matches!(value.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    !value.is_empty()
        && !value.starts_with(['/', '\\'])
        && !drive
        && !value.split(['/', '\\']).any(|segment| segment == "..")
}
