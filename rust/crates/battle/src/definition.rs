//! The reviewed Battles of the selected catalogs, and the definition each event pins.

use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    Revision, Snapshot, public_catalog_entry, public_metadata, read_metadata,
};
use tenkacloud_core::coordination::{REVIEWED_BATTLES, shares_a_plugin};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{Problem, Runtime, organizer_problem_content};

use crate::bundle::bundle;

/// An event keeps the rules it was created with: the plugin itself, not where it came from.
#[derive(Serialize)]
struct CoordinationDefinition<'a> {
    kind: &'static str,
    source: &'a Revision,
    metadata: &'a Map<String, Value>,
    bundle: &'a str,
    digest: String,
}

/// The reviewed Battles that the catalogs contain. Every other Battle stays data: its code is
/// never executed.
pub fn coordination_catalog(snapshots: &[Snapshot]) -> Result<Vec<Problem>> {
    let mut problems = Vec::new();
    for snapshot in snapshots {
        for (problem_id, _) in REVIEWED_BATTLES {
            let directory = snapshot.problem_root.join("battles").join(problem_id);
            if directory.join("metadata.json").exists() {
                problems.push(coordination_problem(&directory, problem_id, snapshot)?);
            }
        }
    }
    Ok(problems)
}

/// Adds the plugins that teams share beside their stacks to the definitions of `stacks`.
pub fn pin_shared_plugins(stacks: &mut [Problem], snapshots: &[Snapshot]) -> Result<()> {
    for problem in stacks {
        if !shares_a_plugin(&problem.problem_id) {
            continue;
        }
        let relative = Path::new("battles").join(&problem.problem_id);
        let mut directories = snapshots
            .iter()
            .map(|each| (each, each.problem_root.join(&relative)));
        let found = directories.find(|(_, directory)| directory.join("metadata.json").exists());
        let Some((snapshot, directory)) = found else {
            fail!("No catalog contains {}.", problem.problem_id);
        };
        let metadata = read_metadata(&directory)?;
        let coordination = metadata.get("interTeamCoordination");
        let Some(plugin) = coordination.and_then(|each| each["plugin"].as_str()) else {
            fail!("{} names no plugin.", problem.problem_id);
        };
        let bundle = bundle(&snapshot.problem_root, &directory.join(plugin))?;
        let mut definition: Map<String, Value> = serde_json::from_str(&problem.definition)?;
        definition.insert("digest".into(), sha256_hex(&bundle).into());
        definition.insert("bundle".into(), bundle.into());
        problem.definition = Value::Object(definition).to_string().into();
    }
    Ok(())
}

fn coordination_problem(
    directory: &Path,
    problem_id: &str,
    snapshot: &Snapshot,
) -> Result<Problem> {
    let metadata = read_metadata(directory)?;
    let field = |name: &str| metadata.get(name).and_then(Value::as_str);
    if field("id") != Some(problem_id) || field("category") != Some("Battle") {
        fail!("Invalid reviewed coordination identity: {problem_id}");
    }
    let coordination = metadata.get("interTeamCoordination");
    let plugin = coordination.and_then(|coordination| coordination.get("plugin")?.as_str());
    let (Some(name), Some(plugin)) = (field("name"), plugin) else {
        fail!("Invalid reviewed coordination metadata: {problem_id}")
    };
    let bundle = bundle(&snapshot.problem_root, &directory.join(plugin))?;
    let definition = serde_json::to_string(&CoordinationDefinition {
        kind: "coordination",
        source: &snapshot.revision,
        metadata: &metadata,
        digest: sha256_hex(&bundle),
        bundle: &bundle,
    })?;
    Ok(Problem {
        problem_id: problem_id.to_owned(),
        name: name.to_owned(),
        public_catalog: Some(public_catalog_entry(&metadata, directory)?),
        organizer_content: organizer_problem_content(&metadata),
        organizer_metadata: Some(public_metadata(&metadata, directory)?.into()),
        runtime: Some(Runtime::Coordination),
        skill_catalog: None,
        definition: definition.into(),
        extra: Map::new(),
    })
}
