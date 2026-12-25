//! The container exercises of the selected catalogs, and the definition each event pins.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    Snapshot, compute_content_digest, problem_directories, public_catalog_entry, public_metadata,
    read_metadata, restore_source_permissions, skill_catalog,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Problem, Runtime, organizer_problem_content};
use tenkacloud_core::{fail, js};
use tenkacloud_files::io_fault;

use crate::loopback::{loopback_url, origin};
use crate::policy::assert_compose_policy;
use crate::problem::{ContainerProblem, container_problem};

/// The one drill the platform fixes: the portal pins it first and recommends it.
pub(crate) const INTRO_DRILL: &str = "sqli-demo";

/// Never part of a problem's identity: tools and authors leave these behind.
const EXCLUDED: [&str; 4] = [".git", "node_modules", ".tenkacloud", "coverage"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CatalogSnapshot {
    pub root: PathBuf,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Value>,
}

/// What an event keeps of a container exercise. It names the source files instead of copying
/// them, so the hashes decide whether they are still the ones the event was created with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DockerDefinition {
    pub problem: ContainerProblem,
    pub compose_text: String,
    pub hashes: IndexMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_snapshot: Option<CatalogSnapshot>,
}

/// The problem that an event pinned, whatever runs it.
pub(crate) fn pinned_problem(definition: &str) -> Result<ContainerProblem> {
    #[derive(Deserialize)]
    struct Pinned {
        problem: ContainerProblem,
    }
    Ok(serde_json::from_str::<Pinned>(definition)?.problem)
}

fn source_hashes(directory: &Path) -> Result<IndexMap<String, String>> {
    let mut hashes = IndexMap::new();
    add_source_hashes(directory, "", &mut hashes)?;
    Ok(hashes)
}

fn add_source_hashes(
    directory: &Path,
    prefix: &str,
    hashes: &mut IndexMap<String, String>,
) -> Result<()> {
    let fault = |error: std::io::Error| io_fault(directory, &error);
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory).map_err(fault)? {
        let entry = entry.map_err(fault)?;
        let Ok(name) = entry.file_name().into_string() else {
            fail!("Problem file name is not UTF-8: {}", entry.path().display())
        };
        if EXCLUDED.contains(&name.as_str()) || name == ".env" || name.starts_with(".env.") {
            continue;
        }
        entries.push((name, entry.file_type().map_err(fault)?));
    }
    entries.sort_by(|left, right| js::locale_compare(&left.0, &right.0));
    for (name, kind) in entries {
        let path = directory.join(&name);
        let relative = format!("{prefix}{name}");
        if kind.is_symlink() {
            fail!("Problem source must not contain a symbolic link: {relative}");
        } else if kind.is_dir() {
            add_source_hashes(&path, &format!("{relative}/"), hashes)?;
        } else if kind.is_file() {
            let content = fs::read(&path).map_err(|error| io_fault(&path, &error))?;
            hashes.insert(relative, js::sha256_hex(content));
        } else {
            fail!("Unsupported problem source file: {relative}");
        }
    }
    Ok(())
}

fn eligible(metadata: &Map<String, Value>) -> bool {
    let field = |section: &str, name: &str| metadata.get(section)?.get(name)?.as_str();
    field("runtime", "provider") == Some("docker")
        && field("runtime", "engine") == Some("compose")
        && matches!(field("scoring", "kind"), Some("verify" | "multi-verify"))
}

fn catalog_problem(directory: &Path, snapshot: Option<CatalogSnapshot>) -> Result<Option<Problem>> {
    if !directory.join("metadata.json").exists() {
        return Ok(None);
    }
    let metadata = read_metadata(directory)?;
    if !eligible(&metadata) {
        return Ok(None);
    }
    let problem = container_problem(directory, &metadata)?;
    let compose_text = fs::read_to_string(&problem.compose_path)
        .map_err(|error| io_fault(&problem.compose_path, &error))?;
    assert_compose_policy(&compose_text, directory, &problem.compose_path)?;
    let mut origins = HashSet::new();
    for url in problem.challenge_endpoints.values() {
        origins.insert(origin(&loopback_url(url, "challengeEndpoints")?));
    }
    if origins.len() > 1 {
        fail!(
            "{} needs multiple isolated gateway origins; it cannot be offered yet.",
            problem.problem_id
        );
    }
    let (problem_id, name) = (problem.problem_id.clone(), problem.name.clone());
    let definition = serde_json::to_string(&DockerDefinition {
        problem,
        compose_text,
        hashes: source_hashes(directory)?,
        catalog_snapshot: snapshot,
    })?;
    Ok(Some(Problem {
        problem_id,
        name,
        public_catalog: Some(public_catalog_entry(&metadata, directory)?),
        organizer_content: organizer_problem_content(&metadata),
        organizer_metadata: Some(public_metadata(&metadata, directory)?.into()),
        runtime: Some(Runtime::Docker),
        skill_catalog: skill_catalog(&metadata, &definition)?,
        definition: definition.into(),
        extra: Map::new(),
    }))
}

/// Every container exercise below `roots`, the intro drill first.
fn catalog(roots: Vec<(PathBuf, Option<CatalogSnapshot>)>) -> Result<Vec<Problem>> {
    let mut problems: Vec<Problem> = Vec::new();
    let mut ids = HashSet::new();
    for (root, snapshot) in roots {
        for directory in problem_directories(&root)? {
            let Some(problem) = catalog_problem(&directory, snapshot.clone())? else {
                continue;
            };
            if !ids.insert(problem.problem_id.clone()) {
                fail!("Duplicate local problem ID: {}", problem.problem_id);
            }
            problems.push(problem);
        }
    }
    problems.sort_by(|left, right| {
        let later = |problem: &Problem| problem.problem_id != INTRO_DRILL;
        let (left_id, right_id) = (&left.problem_id, &right.problem_id);
        let named = || js::locale_compare(left_id, right_id);
        later(left).cmp(&later(right)).then_with(named)
    });
    Ok(problems)
}

/// The container exercises of the selected catalogs.
pub fn docker_catalog(snapshots: &[Snapshot]) -> Result<Vec<Problem>> {
    let root = |snapshot: &Snapshot| {
        let pinned = CatalogSnapshot {
            root: snapshot.directory.clone(),
            digest: snapshot.revision.digest().to_owned(),
            source: Some(serde_json::to_value(&snapshot.revision)?),
        };
        Ok((snapshot.problem_root.clone(), Some(pinned)))
    };
    catalog(snapshots.iter().map(root).collect::<Result<_>>()?)
}

/// The exercises of plain catalog directories, which no digest pins.
#[cfg(test)]
pub(crate) fn docker_catalog_at(roots: &[PathBuf]) -> Result<Vec<Problem>> {
    catalog(roots.iter().map(|root| (root.clone(), None)).collect())
}

impl DockerDefinition {
    pub fn parse(definition: &str) -> Result<Self> {
        Ok(serde_json::from_str(definition)?)
    }

    /// Before anything is built or started from the source files.
    pub fn assert_sources_unchanged(&self) -> Result<()> {
        if let Some(snapshot) = &self.catalog_snapshot {
            if compute_content_digest(&snapshot.root)? != snapshot.digest {
                fail!("The event’s pinned catalog snapshot changed.");
            }
            restore_source_permissions(&snapshot.root)?;
        }
        if source_hashes(&self.problem.problem_dir)? != self.hashes {
            fail!(
                "The event's pinned problem files changed. Restore the original catalog before continuing."
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use serde_json::json;

    use super::*;

    fn write(root: &Path, id: &str, compose: &str, endpoints: Value) {
        let directory = root.join("challenges").join(id);
        fs::create_dir_all(directory.join("local/node_modules")).unwrap();
        let metadata = json!({
            "name": id, "category": "Challenge",
            "runtime": {
                "provider": "docker", "engine": "compose", "entry": "local/docker-compose.yml",
                "challengeEndpoints": endpoints, "verifyUrl": "http://127.0.0.1:18081/verify",
            },
            "scoring": { "kind": "verify", "points": 1 },
        });
        fs::write(directory.join("metadata.json"), metadata.to_string()).unwrap();
        fs::write(directory.join("local/docker-compose.yml"), compose).unwrap();
        fs::write(directory.join("local/.env.local"), "x").unwrap();
        fs::write(directory.join("local/node_modules/x"), "x").unwrap();
    }

    /// The public projection recognises a problem by the name of its catalog root.
    fn catalog_root() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let problems = root.path().join("problems");
        (root, problems)
    }

    const COMPOSE: &str = "services: { app: { image: x } }";

    fn web() -> Value {
        json!({ "Web": "http://127.0.0.1:18080/" })
    }

    #[test]
    fn the_intro_drill_comes_first_and_other_runtimes_are_left_out() {
        let (_directory, root) = catalog_root();
        for id in ["zeta", "sqli-demo", "alpha"] {
            write(&root, id, COMPOSE, web());
        }
        let cloud = root.join("battles/cloud");
        fs::create_dir_all(&cloud).unwrap();
        fs::write(
            cloud.join("metadata.json"),
            r#"{"name":"Cloud","runtime":{"provider":"aws"}}"#,
        )
        .unwrap();
        let problems = docker_catalog_at(std::slice::from_ref(&root)).unwrap();
        let ids: Vec<&str> = problems
            .iter()
            .map(|problem| problem.problem_id.as_str())
            .collect();
        assert_eq!(ids, ["sqli-demo", "alpha", "zeta"]);
        let twice = [root.clone(), root.clone()];
        let refused = docker_catalog_at(&twice).unwrap_err().to_string();
        assert!(refused.contains("Duplicate local problem ID"), "{refused}");
    }

    #[test]
    fn an_unsafe_or_unroutable_exercise_is_never_offered() {
        let endpoints = json!({ "Web": "http://127.0.0.1:1/", "Admin": "http://127.0.0.1:2/" });
        for (compose, endpoints, message) in [
            (
                "services: { app: { privileged: true } }",
                web(),
                "[privileged]",
            ),
            (COMPOSE, endpoints, "multiple isolated gateway origins"),
        ] {
            let (_directory, root) = catalog_root();
            write(&root, "sample", compose, endpoints);
            let refused = docker_catalog_at(std::slice::from_ref(&root)).unwrap_err();
            assert!(refused.to_string().contains(message), "{refused}");
        }
    }

    #[test]
    fn an_event_notices_any_change_of_its_source_files() {
        let (_directory, root) = catalog_root();
        write(&root, "sample", COMPOSE, web());
        let problem = docker_catalog_at(std::slice::from_ref(&root))
            .unwrap()
            .remove(0);
        let definition = DockerDefinition::parse(&problem.definition).unwrap();
        let hashed: Vec<&str> = definition.hashes.keys().map(String::as_str).collect();
        assert_eq!(hashed, ["local/docker-compose.yml", "metadata.json"]);
        definition.assert_sources_unchanged().unwrap();
        let directory = root.join("challenges/sample");
        fs::write(directory.join("local/.env"), "ignored").unwrap();
        definition.assert_sources_unchanged().unwrap();
        fs::write(directory.join("new"), "").unwrap();
        let refused = definition.assert_sources_unchanged().unwrap_err();
        assert!(refused.to_string().contains("pinned problem files changed"));
        symlink("/etc", directory.join("link")).unwrap();
        let refused = definition.assert_sources_unchanged().unwrap_err();
        assert!(refused.to_string().contains("symbolic link: link"));
    }
}
