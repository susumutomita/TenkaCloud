//! The Battles of the selected catalogs that need no environment, and the definition each event
//! pins.

use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    Revision, Snapshot, plays_without_a_stack, problem_directories, public_catalog_entry,
    public_metadata, read_metadata,
};
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::coordination::coordinates;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{LeftOut, Problem, Runtime, organizer_problem_content};
use tenkacloud_files::io_fault;

use crate::plugin::BundleLoader;

/// An event keeps the rules it was created with: the plugin itself, not where it came from.
#[derive(Serialize)]
struct CoordinationDefinition<'a> {
    kind: &'static str,
    source: &'a Revision,
    metadata: &'a Map<String, Value>,
    bundle: &'a str,
    digest: String,
}

/// The Battles that are nothing but their rules, and why others of them cannot be played here.
pub fn coordination_catalog(snapshots: &[Snapshot]) -> Result<(Vec<Problem>, Vec<LeftOut>)> {
    coordination_catalog_where(snapshots, |_| true)
}

/// During inspection, skip only directories that failed the structural checks.
pub fn coordination_catalog_where(
    snapshots: &[Snapshot],
    include: impl Fn(&Path) -> bool,
) -> Result<(Vec<Problem>, Vec<LeftOut>)> {
    let (mut problems, mut left_out) = (Vec::new(), Vec::new());
    for snapshot in snapshots {
        for directory in problem_directories(&snapshot.problem_root)? {
            if !include(&directory) || !directory.join("metadata.json").exists() {
                continue;
            }
            let metadata = read_metadata(&directory)?;
            if !plays_without_a_stack(&metadata) {
                continue;
            }
            let problem_id = directory.file_name().unwrap_or_default().to_string_lossy();
            match coordination_problem(&directory, &problem_id, &metadata, snapshot) {
                Ok(problem) => problems.push(problem),
                Err(reason) => left_out.push(LeftOut::new(&problem_id, &reason)),
            }
        }
    }
    keep_playable(&mut problems, &mut left_out);
    Ok((problems, left_out))
}

/// Leaves out the problems whose rules do not load, with the reason. One of them would otherwise
/// fail in the middle of an event, or keep a whole service from being deployed.
pub fn keep_playable(problems: &mut Vec<Problem>, left_out: &mut Vec<LeftOut>) {
    problems.retain(|problem| {
        if !coordinates(problem) {
            return true;
        }
        let broken = BundleLoader::new().load(&problem.definition).err();
        if let Some(error) = &broken {
            let reason = Fault::internal(format!("its rules do not load: {error}"));
            left_out.push(LeftOut::new(&problem.problem_id, &reason));
        }
        broken.is_none()
    });
}

fn coordination_problem(
    directory: &Path,
    problem_id: &str,
    metadata: &Map<String, Value>,
    snapshot: &Snapshot,
) -> Result<Problem> {
    let field = |name: &str| metadata.get(name).and_then(Value::as_str);
    if field("id") != Some(problem_id) {
        fail!("its id is not the name of its directory");
    }
    let Some(name) = field("name") else {
        fail!("its metadata has no name");
    };
    let script = snapshot.rules(directory)?;
    let bundle = fs::read_to_string(&script).map_err(|error| io_fault(&script, &error))?;
    let definition = serde_json::to_string(&CoordinationDefinition {
        kind: "coordination",
        source: &snapshot.revision,
        metadata,
        digest: sha256_hex(&bundle),
        bundle: &bundle,
    })?;
    let shown = snapshot.shown(directory);
    Ok(Problem {
        problem_id: problem_id.to_owned(),
        name: name.to_owned(),
        public_catalog: Some(public_catalog_entry(metadata, &shown)),
        organizer_content: organizer_problem_content(metadata),
        organizer_metadata: Some(public_metadata(metadata, &shown).into()),
        runtime: Some(Runtime::Coordination),
        skill_catalog: None,
        definition: definition.into(),
        extra: Map::new(),
    })
}
