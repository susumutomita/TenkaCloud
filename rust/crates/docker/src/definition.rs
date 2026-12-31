//! The container exercises of the selected catalogs, and the definition each event pins.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_catalog::{
    Finding, Snapshot, compute_content_digest, problem_directories, public_catalog_entry,
    public_metadata, read_metadata, restore_source_permissions, skill_catalog,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{LeftOut, Problem, Runtime, organizer_problem_content};
use tenkacloud_core::{fail, js};
use tenkacloud_files::io_fault;

use crate::loopback::{loopback_url, origin};
use crate::policy::assert_compose_policy;
use crate::problem::{ContainerProblem, container_problem};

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

fn catalog_problem(
    directory: &Path,
    source: Option<&Snapshot>,
    inspect_all: bool,
) -> Result<Option<Problem>> {
    if !directory.join("metadata.json").exists() {
        return Ok(None);
    }
    let metadata = read_metadata(directory)?;
    let docker = metadata
        .get("runtime")
        .and_then(|r| r.get("provider"))
        .and_then(Value::as_str)
        == Some("docker");
    if !(eligible(&metadata) || inspect_all && docker) {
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
    let pinned = |source: &Snapshot| -> Result<CatalogSnapshot> {
        Ok(CatalogSnapshot {
            root: source.directory.clone(),
            digest: source.revision.digest().to_owned(),
            source: Some(serde_json::to_value(&source.revision)?),
        })
    };
    let definition = serde_json::to_string(&DockerDefinition {
        problem,
        compose_text,
        hashes: source_hashes(directory)?,
        catalog_snapshot: source.map(pinned).transpose()?,
    })?;
    let shown = source.map(|source| source.shown(directory));
    let shown = shown.unwrap_or_default();
    Ok(Some(Problem {
        problem_id,
        name,
        public_catalog: Some(public_catalog_entry(&metadata, &shown)),
        organizer_content: organizer_problem_content(&metadata),
        organizer_metadata: Some(public_metadata(&metadata, &shown).into()),
        runtime: Some(Runtime::Docker),
        skill_catalog: skill_catalog(&metadata, &definition)?,
        definition: definition.into(),
        extra: Map::new(),
    }))
}

/// A definition failure safe to show in both the terminal and the organizer catalog.
pub struct DockerIssue {
    pub problem_id: String,
    pub finding: Finding,
}

impl DockerIssue {
    fn new(root: &Path, directory: &Path, error: &tenkacloud_core::error::Fault) -> Result<Self> {
        // Only map known rules to fixed messages. Never pass through Compose or parser output.
        let reason = error.to_string();
        let (path, message) = if reason.starts_with("compose file was not found:") {
            (
                "runtime.entry",
                "add the Compose file or correct its relative path",
            )
        } else if reason.starts_with("scoring")
            || reason.contains("expected \"verify\" or \"multi-verify\"")
        {
            (
                "scoring",
                "use verify or multi-verify with positive points and valid checks",
            )
        } else if reason.starts_with("runtime.verifyUrl") {
            (
                "runtime.verifyUrl",
                "provide a valid loopback verification URL",
            )
        } else if reason.starts_with("runtime.challengeEndpoints")
            || reason.contains("multiple isolated gateway origins")
        {
            (
                "runtime.challengeEndpoints",
                "declare loopback endpoints with one gateway origin",
            )
        } else {
            (
                "runtime",
                "check the Compose engine, file, service definitions and endpoints",
            )
        };
        let relative = directory
            .strip_prefix(root)
            .map_err(|_| tenkacloud_core::error::Fault::internal("Invalid Docker problem path"))?;
        Ok(Self {
            problem_id: directory
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            finding: Finding {
                code: "PROBLEM_NOT_OFFERED",
                file: relative.join("metadata.json").display().to_string(),
                path: path.into(),
                message: message.into(),
            },
        })
    }

    pub fn unavailable(self) -> LeftOut {
        let finding = self.finding;
        LeftOut {
            problem_id: self.problem_id,
            name: None,
            english_name: None,
            lacks: "docker_definition".into(),
            reason: format!(
                "[{}] {} — {}",
                finding.code,
                finding.place(),
                finding.message
            ),
        }
    }
}

/// Every container exercise below `roots`.
fn catalog(
    roots: &[(&Path, Option<&Snapshot>)],
    mut rejected: Option<&mut Vec<DockerIssue>>,
    include: impl Fn(&Path) -> bool,
) -> Result<Vec<Problem>> {
    let mut problems: Vec<Problem> = Vec::new();
    let mut ids = HashSet::new();
    for (root, source) in roots {
        for directory in problem_directories(root)? {
            if !include(&directory) {
                continue;
            }
            let problem = match catalog_problem(&directory, *source, rejected.is_some()) {
                Ok(Some(problem)) => problem,
                Ok(None) => continue,
                Err(error) => {
                    let Some(left_out) = rejected.as_deref_mut() else {
                        return Err(error);
                    };
                    let base = source.map_or(*root, |snapshot| snapshot.directory.as_path());
                    left_out.push(DockerIssue::new(base, &directory, &error)?);
                    continue;
                }
            };
            if !ids.insert(problem.problem_id.clone()) {
                fail!("Duplicate local problem ID: {}", problem.problem_id);
            }
            problems.push(problem);
        }
    }
    problems.sort_by(|left, right| js::locale_compare(&left.problem_id, &right.problem_id));
    Ok(problems)
}

/// Read display names for omitted Docker challenges without constructing their runtime definitions.
pub fn unavailable_docker(snapshots: &[Snapshot]) -> Result<Vec<LeftOut>> {
    let mut omitted = Vec::new();
    for source in snapshots {
        for directory in problem_directories(&source.problem_root)? {
            if !directory.join("metadata.json").exists() {
                continue;
            }
            let metadata = read_metadata(&directory)?;
            if !eligible(&metadata) {
                continue;
            }
            let Some(id) = directory.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let pick = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
            omitted.push(LeftOut {
                problem_id: id.into(),
                name: pick(metadata.get("name")),
                english_name: pick(
                    metadata
                        .get("i18n")
                        .and_then(|value| value.get("en"))
                        .and_then(|value| value.get("name")),
                ),
                lacks: "docker".into(),
                reason: "Docker is not available on this computer.".into(),
            });
        }
    }
    Ok(omitted)
}

/// The container exercises of the selected catalogs.
pub fn docker_catalog(snapshots: &[Snapshot]) -> Result<Vec<Problem>> {
    let snapshots = snapshots.iter();
    let roots = snapshots.map(|source| (&*source.problem_root, Some(source)));
    catalog(&roots.collect::<Vec<_>>(), None, |_| true)
}

/// Keep each broken Compose exercise separate from the exercises that can run.
pub fn docker_offer(snapshots: &[Snapshot]) -> Result<(Vec<Problem>, Vec<DockerIssue>)> {
    docker_offer_where(snapshots, |_| true)
}

/// During inspection, skip only directories that failed the structural checks.
pub fn docker_offer_where(
    snapshots: &[Snapshot],
    include: impl Fn(&Path) -> bool,
) -> Result<(Vec<Problem>, Vec<DockerIssue>)> {
    let roots = snapshots
        .iter()
        .map(|source| (&*source.problem_root, Some(source)));
    let mut rejected = Vec::new();
    let problems = catalog(&roots.collect::<Vec<_>>(), Some(&mut rejected), include)?;
    Ok((problems, rejected))
}

/// The exercises of plain catalog directories, which no digest pins.
#[cfg(test)]
pub(crate) fn docker_catalog_at(roots: &[PathBuf]) -> Result<Vec<Problem>> {
    catalog(
        &roots.iter().map(|root| (&**root, None)).collect::<Vec<_>>(),
        None,
        |_| true,
    )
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
    fn exercises_are_in_order_and_other_runtimes_are_left_out() {
        let (_directory, root) = catalog_root();
        for id in ["zeta", "middle", "alpha"] {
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
        assert_eq!(ids, ["alpha", "middle", "zeta"]);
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
