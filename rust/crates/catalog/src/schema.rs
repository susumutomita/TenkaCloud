//! What an acquired tree must satisfy before it can become a snapshot.

use std::path::Path;

use jsonschema::Validator;
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use url::Url;

use crate::internal;
use crate::pack::{self, MANIFEST_NAME};
use crate::problems::{directory_name, problem_directories, read_raw_metadata};

/// The contract of every `metadata.json` outside an SDK pack, shared with the web builds.
pub(crate) const METADATA_SCHEMA: &str =
    include_str!("../../../../scripts/problem-pack/catalog-schema.json");

/// Validates the tree and returns where its problems are, relative to it.
pub(crate) fn validated_problems_root(directory: &Path) -> Result<String> {
    let root = if directory.join(MANIFEST_NAME).exists() {
        pack::validate(directory)?.problems_root
    } else {
        validate_tree(directory)?;
        ".".to_owned()
    };
    let problems = problem_directories(&directory.join(&root))?;
    if problems.is_empty() {
        fail!("Catalog contains no problem metadata");
    }
    for directory in &problems {
        if identity(&read_raw_metadata(directory)?) != Some(directory_name(directory)) {
            fail!("Catalog metadata identity must match its directory");
        }
    }
    Ok(root)
}

fn validate_tree(root: &Path) -> Result<()> {
    let problems = problem_directories(root)?;
    if problems.is_empty() {
        fail!("Catalog contains no problems");
    }
    let validator = metadata_validator()?;
    let mut ids = Vec::new();
    for directory in &problems {
        let label = format!("Invalid catalog metadata: {}", directory.display());
        let metadata = Value::Object(read_raw_metadata(directory)?);
        if let Err(error) = validator.validate(&metadata) {
            fail!("{label}: {} {error}", error.instance_path());
        }
        let Value::Object(metadata) = metadata else {
            fail!("{label}");
        };
        let id = directory_name(directory);
        if identity(&metadata) != Some(id) || !metadata.get("name").is_some_and(Value::is_string) {
            fail!("{label}");
        }
        if ids.contains(&id) {
            fail!("Duplicate catalog problem ID: {id}");
        }
        ids.push(id);
        for file in ["README.md", "README.ja.md"] {
            if !directory.join(file).exists() {
                fail!("Missing {file}: {}", directory.display());
            }
        }
    }
    Ok(())
}

fn identity(metadata: &Map<String, Value>) -> Option<&str> {
    metadata.get("id").and_then(Value::as_str)
}

fn metadata_validator() -> Result<Validator> {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft7)
        .with_format("uri", |value: &str| Url::parse(value).is_ok())
        .should_validate_formats(true)
        .build(&serde_json::from_str(METADATA_SCHEMA)?)
        .map_err(|error| internal("The embedded metadata schema is invalid", error))
}
