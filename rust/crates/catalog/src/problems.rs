//! Finding problems below a catalog root and reading their metadata.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};

use crate::digest::read_json;
use crate::io_fault;

mod translations;

pub(crate) const CATEGORIES: [&str; 2] = ["challenges", "battles"];

/// `challenges/*` then `battles/*`, each in name order.
pub fn problem_directories(root: &Path) -> Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    for category in CATEGORIES {
        let parent = root.join(category);
        let names = directory_names(&parent)?;
        result.extend(names.iter().map(|name| parent.join(name)));
    }
    Ok(result)
}

/// Names of the unlinked directories below `parent`; none when it does not exist.
pub(crate) fn directory_names(parent: &Path) -> Result<Vec<String>> {
    if !parent.exists() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(parent).map_err(io_fault("list", parent))? {
        let entry = entry.map_err(io_fault("list", parent))?;
        let kind = entry.file_type();
        if !kind.map_err(io_fault("inspect", &entry.path()))?.is_dir() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            fail!(
                "Catalog directory name is not UTF-8: {}",
                entry.path().display()
            );
        };
        names.push(name);
    }
    names.sort_by(|left, right| js::locale_compare(left, right));
    Ok(names)
}

/// The last segment of a problem directory, which is also its problem ID.
pub(crate) fn directory_name(directory: &Path) -> &str {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// `metadata.json` of one problem, in the vocabulary the host uses.
pub fn read_metadata(directory: &Path) -> Result<Map<String, Value>> {
    let mut metadata = catalog_metadata(read_raw_metadata(directory)?);
    translations::load(directory, &mut metadata)?;
    Ok(metadata)
}

pub(crate) fn read_raw_metadata(directory: &Path) -> Result<Map<String, Value>> {
    match read_json(&directory.join("metadata.json"))? {
        Value::Object(metadata) => Ok(metadata),
        _ => fail!("Invalid catalog metadata: {}", directory.display()),
    }
}

/// The source of the rules that the teams of a problem play together by, if it has any.
pub fn plugin(metadata: &Map<String, Value>) -> Option<&str> {
    metadata
        .get("interTeamCoordination")?
        .get("plugin")?
        .as_str()
}

/// Whether a problem is nothing but those rules: a Battle that nobody needs an environment for,
/// because the rules also count the points.
pub fn plays_without_a_stack(metadata: &Map<String, Value>) -> bool {
    let scoring = metadata.get("scoring").filter(|scoring| !scoring.is_null());
    metadata.get("category").and_then(Value::as_str) == Some("Battle")
        && plugin(metadata).is_some()
        && scoring.is_none()
}

/// Adapts the SDK's title/category vocabulary to the catalog's.
pub fn catalog_metadata(raw: Map<String, Value>) -> Map<String, Value> {
    if raw.get("name").is_some_and(Value::is_string) {
        return raw;
    }
    let mut result = raw.clone();
    set(
        &mut result,
        "name",
        either(&raw, "title").or_else(|| raw.get("id").cloned()),
    );
    let battle = raw.get("category").and_then(Value::as_str) == Some("battles");
    let category = if battle { "Battle" } else { "Challenge" };
    set(&mut result, "category", Some(category.into()));
    let defaults = [
        ("status", json!("ready")),
        ("difficulty", json!(1)),
        ("estimatedDuration", json!("")),
        ("shortDescription", json!("")),
        ("learningGoals", json!([])),
        ("tags", json!([])),
    ];
    for (key, default) in defaults {
        set(&mut result, key, Some(either(&raw, key).unwrap_or(default)));
    }
    let runtime = raw.get("runtime");
    let field = |key: &str| runtime.and_then(|runtime| runtime.get(key));
    let text = |key: &str| field(key).and_then(Value::as_str);
    if text("provider") == Some("aws") && text("engine") == Some("cloudformation") {
        let template = either(&raw, "cfnTemplate").or_else(|| field("entry").cloned());
        set(&mut result, "cfnTemplate", template);
    }
    result
}

/// `value ?? undefined`.
fn either(raw: &Map<String, Value>, key: &str) -> Option<Value> {
    raw.get(key).filter(|value| !value.is_null()).cloned()
}

/// Assigns in place, or removes a member JavaScript would leave `undefined`.
fn set(target: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            target.insert(key.to_owned(), value);
        }
        None => {
            target.shift_remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapted(raw: Value) -> String {
        let Value::Object(raw) = raw else {
            panic!("expected an object")
        };
        serde_json::to_string(&catalog_metadata(raw)).unwrap()
    }

    #[test]
    fn sdk_packs_gain_the_catalog_vocabulary_in_the_typescript_key_order() {
        // Expected text printed by `JSON.stringify(catalogMetadata(raw))`.
        assert_eq!(
            adapted(
                json!({"id": "p", "title": "T", "category": "battles", "tags": null,
                "runtime": {"provider": "aws", "engine": "cloudformation", "entry": "t.yaml"}})
            ),
            r#"{"id":"p","title":"T","category":"Battle","tags":[],"runtime":{"provider":"aws","engine":"cloudformation","entry":"t.yaml"},"name":"T","status":"ready","difficulty":1,"estimatedDuration":"","shortDescription":"","learningGoals":[],"cfnTemplate":"t.yaml"}"#
        );
        let named = json!({"name": "N", "category": "anything", "status": null});
        assert_eq!(adapted(named.clone()), named.to_string());
    }
}
