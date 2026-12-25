//! A pack to begin with, which passes the inspection as it is.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{MANIFEST_NAME, PLATFORM_VERSION};
use crate::io_fault;

const ID: &str = "com.example.starter";
const PROBLEM: &str = "problems/challenges/hello-world";

/// Where a new pack's problem can run: provider and engine, the artifact, and its first content.
const STARTERS: [(&str, &str, &str); 4] = [
    (
        "aws/cloudformation",
        "template.yaml",
        "AWSTemplateFormatVersion: '2010-09-09'\n\
         Description: Starter deploy body. Replace the resources with your problem.\n\
         Resources: {}\n",
    ),
    (
        "gcp/infra-manager",
        "main.tf",
        "# Starter Infrastructure Manager (Terraform) deploy body.\n\
         # Replace with the resources your problem provisions.\n\
         terraform {\n  required_version = \">= 1.5.0\"\n}\n",
    ),
    (
        "azure/bicep",
        "main.bicep",
        "// Starter Bicep deploy body. Replace with your problem's resources.\n\
         targetScope = 'resourceGroup'\n",
    ),
    (
        "sakura/apprun",
        "apprun.yaml",
        "# Starter Sakura AppRun deploy body. Replace with your problem's app spec.\n\
         name: hello-world\n\
         components: []\n",
    ),
];

/// What [`create_pack`] can start from. The first is the usual one.
pub const RUNTIMES: [&str; 4] = [STARTERS[0].0, STARTERS[1].0, STARTERS[2].0, STARTERS[3].0];

/// Writes a pack with one problem into a new or empty directory, and returns its files.
pub fn create_pack(directory: &Path, runtime: &str) -> Result<Vec<String>> {
    let starter = STARTERS.iter().find(|(name, ..)| *name == runtime);
    let Some((runtime, artifact, body)) = starter else {
        fail!(
            "Unsupported runtime '{runtime}'. Supported: {}.",
            RUNTIMES.join(", ")
        );
    };
    let (provider, engine) = runtime.split_once('/').unwrap_or_default();
    fs::create_dir_all(directory).map_err(io_fault("create", directory))?;
    let mut entries = fs::read_dir(directory).map_err(io_fault("list", directory))?;
    if entries.next().is_some() {
        fail!(
            "{} is not empty. Name a new directory, so that nothing is overwritten.",
            directory.display()
        );
    }
    let major = PLATFORM_VERSION.split('.').next().unwrap_or_default();
    let manifest = json!({
        "schemaVersion": 1,
        "id": ID,
        "version": "0.1.0",
        "core": format!("^{major}.0.0"),
        "title": "Starter pack",
        "description": "A scaffolded TenkaCloud problem pack. Edit the metadata and artifact, then validate.",
        "license": "Apache-2.0",
        "problemsRoot": "problems",
        "requiredRuntimes": [{ "provider": provider, "engine": engine }],
    });
    let metadata = json!({
        "id": "hello-world",
        "title": "Hello World",
        "category": "challenges",
        "description": "A starter problem. Replace this with your own challenge.",
        "runtime": { "provider": provider, "engine": engine, "entry": artifact },
    });
    let readme = include_str!("starter.md")
        .replace("{id}", ID)
        .replace("{runtime}", runtime)
        .replace("{artifact}", artifact);
    let files = [
        (MANIFEST_NAME.to_owned(), text(&manifest)?),
        ("README.md".to_owned(), readme),
        (format!("{PROBLEM}/metadata.json"), text(&metadata)?),
        (format!("{PROBLEM}/{artifact}"), (*body).to_owned()),
    ];
    let problem = directory.join(PROBLEM);
    fs::create_dir_all(&problem).map_err(io_fault("create", &problem))?;
    for (name, content) in &files {
        let path = directory.join(name);
        fs::write(&path, content).map_err(io_fault("write", &path))?;
    }
    Ok(files.into_iter().map(|(name, _)| name).collect())
}

fn text(value: &Value) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(value)?))
}
