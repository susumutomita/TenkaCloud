//! A pack to begin with, which passes the inspection as it is.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{MANIFEST_NAME, PLATFORM_VERSION};
use crate::io_fault;

const ID: &str = "com.example.starter";
pub(super) const FIRST_PROBLEM: &str = "first-secret";

const STARTERS: [(&str, &str, &str); 5] = [
    (
        "aws/cloudformation",
        "template.yaml",
        include_str!("example/template.yaml"),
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
    (
        "docker/compose",
        "local/docker-compose.yml",
        include_str!("coffee/compose.yaml"),
    ),
];

/// What [`create_pack`] can start from. The first is the usual one.
pub const RUNTIMES: [&str; 5] = [
    STARTERS[0].0,
    STARTERS[1].0,
    STARTERS[2].0,
    STARTERS[3].0,
    STARTERS[4].0,
];

/// A problem whose flag its stack puts into an output, with tests of its scoring.
pub(super) const EXAMPLE_METADATA: &str = include_str!("example/metadata.json");
pub(super) const EXAMPLE_FLAG: &str = "TC{${FlagSeed}}";
const EXAMPLE: [(&str, &str); 3] = [
    ("metadata.json", EXAMPLE_METADATA),
    ("template.yaml", include_str!("example/template.yaml")),
    ("tests/flag.json", include_str!("example/tests/flag.json")),
];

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
        "name": "Hello World",
        "category": "Challenge",
        "status": "ready",
        "difficulty": 1,
        "estimatedDuration": "5 min",
        "shortDescription": "Say hello.",
        "description": "A starter problem. Replace this with your own challenge.",
        "tags": ["starter"],
        "exposedPorts": [{ "port": 443, "name": "Web" }],
        "learningGoals": ["Replace this with what players learn."],
        "runtime": { "provider": provider, "engine": engine, "entry": artifact },
    });
    let readme = include_str!("starter.md")
        .replace("{id}", ID)
        .replace("{runtime}", runtime)
        .replace("{artifact}", artifact);
    let manifest = text(&manifest)?;
    let mut files = vec![
        (MANIFEST_NAME.to_owned(), manifest.as_str()),
        ("README.md".into(), &readme),
        ("AGENTS.md".into(), include_str!("author.md")),
        ("CLAUDE.md".into(), "@AGENTS.md\n"),
    ];
    let metadata = text(&metadata)?;
    let other = [("metadata.json", metadata.as_str()), (*artifact, *body)];
    let (id, problem): (_, &[(&str, &str)]) = match *runtime {
        "aws/cloudformation" => (FIRST_PROBLEM, &EXAMPLE),
        "docker/compose" => (
            "free-coffee",
            &[
                ("metadata.json", include_str!("coffee/metadata.json")),
                (*artifact, *body),
                ("local/Dockerfile", include_str!("coffee/Dockerfile")),
                ("local/app/server.mjs", include_str!("coffee/server.mjs")),
                ("tests/verify.json", include_str!("coffee/verify.json")),
            ],
        ),
        _ => ("hello-world", &other),
    };
    for (file, contents) in problem {
        files.push((format!("problems/challenges/{id}/{file}"), contents));
    }
    write_new(directory, &files)
}

pub fn create_example(directory: &Path) -> Result<Vec<String>> {
    let id = directory
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !(3..=32).contains(&id.len()) || !tenkacloud_core::ports::valid_problem_id(id) {
        fail!(
            "Use a directory name of 3 to 32 lowercase letters, digits or hyphens starting with a letter or digit."
        );
    }
    let example = EXAMPLE.map(|(name, data)| (name, data.replace(FIRST_PROBLEM, id)));
    let files = example
        .each_ref()
        .map(|(name, data)| (name.to_string(), data.as_str()));
    write_new(directory, &files)
}

fn write_new(directory: &Path, files: &[(String, &str)]) -> Result<Vec<String>> {
    fs::create_dir_all(directory).map_err(io_fault("create", directory))?;
    let mut entries = fs::read_dir(directory).map_err(io_fault("list", directory))?;
    if entries.next().is_some() {
        fail!(
            "{} is not empty. Name a new directory, so that nothing is overwritten.",
            directory.display()
        );
    }
    for (name, content) in files {
        let path = directory.join(name);
        let parent = path.parent().unwrap_or(directory);
        fs::create_dir_all(parent).map_err(io_fault("create", parent))?;
        fs::write(&path, content).map_err(io_fault("write", &path))?;
    }
    Ok(files.iter().map(|(name, _)| (*name).to_owned()).collect())
}

fn text(value: &Value) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(value)?))
}
