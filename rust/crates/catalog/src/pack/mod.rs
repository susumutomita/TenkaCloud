//! The offline contract of an SDK problem pack (`tenkacloud-pack.json`).

mod manifest;
mod runtime;
mod sections;
mod semver;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::digest::read_json;
use crate::problems::directory_names;
use manifest::Manifest;
pub use runtime::{Target as RuntimeTarget, targets as runtime_targets};

pub(crate) const MANIFEST_NAME: &str = "tenkacloud-pack.json";
/// The platform version packs declare compatibility with.
pub const PLATFORM_VERSION: &str = env!("TENKACLOUD_VERSION");

pub(crate) struct Pack {
    /// Relative path holding `<category>/<id>/metadata.json`.
    pub problems_root: String,
}

/// Refuses a pack with any problem in its manifest, metadata, artifacts or core requirement.
pub(crate) fn validate(directory: &Path) -> Result<Pack> {
    let manifest = manifest::read(&directory.join(MANIFEST_NAME))?;
    let mut findings = Vec::new();
    let mut ids = HashSet::new();
    for problem in discover(directory, &manifest.problems_root, &mut findings)? {
        if !ids.insert(problem.id.clone()) {
            findings.push(format!(
                "{}: duplicate problem id {}",
                problem.label, problem.id
            ));
        }
        problem.check(directory, &manifest, &mut findings);
    }
    if !findings.is_empty() {
        fail!("Invalid problem pack: {}", findings.join("; "));
    }
    if !semver::satisfies(PLATFORM_VERSION, &manifest.core) {
        fail!(
            "Catalog requires core {}; this platform is {PLATFORM_VERSION}",
            manifest.core
        );
    }
    Ok(Pack {
        problems_root: manifest.problems_root,
    })
}

struct Problem {
    id: String,
    directory: PathBuf,
    /// The pack-relative metadata path, for messages.
    label: String,
    metadata: Map<String, Value>,
}

fn discover(directory: &Path, root: &str, findings: &mut Vec<String>) -> Result<Vec<Problem>> {
    let mut problems = Vec::new();
    let Some(base) = inside(directory, root, directory).filter(|base| base.is_dir()) else {
        fail!("Invalid problem pack: problemsRoot '{root}' was not found under the pack root");
    };
    for category in directory_names(&base)? {
        for name in directory_names(&base.join(&category))? {
            let directory = base.join(&category).join(&name);
            let path = directory.join("metadata.json");
            if !path.exists() {
                continue;
            }
            let label = format!("{root}/{category}/{name}/metadata.json");
            let Ok(Value::Object(metadata)) = read_json(&path) else {
                findings.push(format!("{label}: not a readable JSON object"));
                continue;
            };
            let id = metadata.get("id").and_then(Value::as_str);
            let Some(id) = id.filter(|id| !id.is_empty()).map(str::to_owned) else {
                findings.push(format!("{label}: must declare a non-empty string 'id'"));
                continue;
            };
            problems.push(Problem {
                id,
                directory,
                label,
                metadata,
            });
        }
    }
    Ok(problems)
}

impl Problem {
    fn check(&self, pack: &Path, manifest: &Manifest, findings: &mut Vec<String>) {
        let mut report = |message: String| findings.push(format!("{}: {message}", self.label));
        sections::check(&self.metadata, &mut report);
        let targets = match runtime::targets(&self.metadata) {
            Ok(targets) => targets,
            Err(message) => return report(message),
        };
        for target in targets {
            let artifact = inside(&self.directory, &target.entry, pack);
            if !artifact.is_some_and(|path| is_deployable(&path)) {
                report(format!(
                    "artifact '{}' was not found in the pack",
                    target.entry
                ));
            }
            if !manifest.declares(&target.provider, &target.engine) {
                report(format!(
                    "runtime '{}/{}' is not in the manifest's requiredRuntimes",
                    target.provider, target.engine
                ));
            }
        }
    }
}

/// `relative` below `base`, only when it stays inside `boundary` even after following links.
fn inside(base: &Path, relative: &str, boundary: &Path) -> Option<PathBuf> {
    let absolute = relative.starts_with('/') || Path::new(relative).is_absolute();
    let climbs = relative.split(['/', '\\']).any(|segment| segment == "..");
    if relative.is_empty() || absolute || climbs {
        return None;
    }
    let path = base.join(relative);
    let real = fs::canonicalize(&path).ok()?;
    real.starts_with(fs::canonicalize(boundary).ok()?)
        .then_some(path)
}

/// A file or directory of a problem that `relative` names, unless it is outside of the problem.
pub fn problem_file(directory: &Path, relative: &str) -> Option<PathBuf> {
    inside(directory, relative, directory)
}

/// A single template file, or a module directory holding at least one file.
fn is_deployable(path: &Path) -> bool {
    if path.is_file() {
        return true;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_type()
            .is_ok_and(|kind| kind.is_file() || (kind.is_dir() && is_deployable(&entry.path())))
    })
}
