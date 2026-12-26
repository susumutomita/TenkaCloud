//! The offline contract of an SDK problem pack (`tenkacloud-pack.json`).

mod harness;
mod manifest;
mod runtime;
mod scaffold;
mod sections;
mod semver;
mod tutorial;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::json;
use crate::problems::directory_names;
pub use harness::{Tested, test_pack};
use manifest::Manifest;
pub use runtime::{Target as RuntimeTarget, targets as runtime_targets};
pub use scaffold::{RUNTIMES, create_example, create_pack};
pub use tutorial::verify_tutorial;

pub(crate) const MANIFEST_NAME: &str = "tenkacloud-pack.json";
/// The platform version packs declare compatibility with.
pub const PLATFORM_VERSION: &str = env!("TENKACLOUD_VERSION");

pub(crate) struct Pack {
    /// Relative path holding `<category>/<id>/metadata.json`.
    pub problems_root: String,
}

/// One thing that is wrong with a pack.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// Relative to the pack, or `.` for the pack itself.
    pub file: String,
    /// The member of `file`, such as `endpoints[0]`, or nothing.
    pub path: String,
    /// What tools switch on. It never changes its meaning, unlike the message.
    pub code: &'static str,
    pub message: String,
}

impl Finding {
    pub fn place(&self) -> String {
        if self.path.is_empty() {
            self.file.clone()
        } else {
            format!("{}:{}", self.file, self.path)
        }
    }
}

/// What its author can learn about a pack without deploying it.
#[derive(Debug, Default)]
pub struct Inspection {
    /// In a fixed order. A pack without any can be hosted by the platform its `core` names.
    pub findings: Vec<Finding>,
    pub problem_ids: Vec<String>,
    manifest: Option<Manifest>,
    problems: Vec<Problem>,
}

impl Inspection {
    /// The ID and the version of the pack, unless its manifest is invalid.
    pub fn edition(&self) -> Option<(&str, &str)> {
        let manifest = self.manifest.as_ref()?;
        Some((&manifest.id, &manifest.version))
    }
}

/// Reads the manifest, the metadata and the names of the artifacts, and runs nothing.
pub fn inspect_pack(directory: &Path) -> Result<Inspection> {
    let mut inspection = Inspection::default();
    inspection.examine(directory)?;
    inspection.findings.sort();
    Ok(inspection)
}

/// Refuses a pack with any problem in its manifest, metadata, artifacts or core requirement.
pub(crate) fn validate(directory: &Path) -> Result<Pack> {
    let Inspection {
        findings, manifest, ..
    } = inspect_pack(directory)?;
    let findings: Vec<String> = findings
        .into_iter()
        .map(|finding| format!("{}: {}", finding.place(), finding.message))
        .collect();
    let Some(manifest) = manifest.filter(|_| findings.is_empty()) else {
        fail!("Invalid problem pack: {}", findings.join("; "));
    };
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

impl Inspection {
    fn find(&mut self, code: &'static str, file: &str, path: &str, message: impl Into<String>) {
        self.findings.push(Finding {
            file: file.to_owned(),
            path: path.to_owned(),
            code,
            message: message.into(),
        });
    }

    fn examine(&mut self, directory: &Path) -> Result<()> {
        if !directory.is_dir() {
            let message = format!("name the existing directory that contains {MANIFEST_NAME}");
            self.find("PACK_DIR_MISSING", ".", "", message);
            return Ok(());
        }
        let Some(manifest) = self.read_manifest(&directory.join(MANIFEST_NAME)) else {
            return Ok(());
        };
        let root = manifest.problems_root.clone();
        match inside(directory, &root, directory) {
            None => self.find(
                "PACK_PROBLEMS_ROOT_TRAVERSAL",
                MANIFEST_NAME,
                "problemsRoot",
                format!("problemsRoot '{root}' leads out of the pack"),
            ),
            Some(base) if !base.is_dir() => self.find(
                "PACK_PROBLEMS_ROOT_MISSING",
                MANIFEST_NAME,
                "problemsRoot",
                format!("problemsRoot '{root}' was not found in the pack"),
            ),
            Some(base) => {
                let problems = self.discover(&base, &root)?;
                self.name(&problems);
                for problem in &problems {
                    problem.check(directory, &manifest, self);
                }
                self.problems = problems;
            }
        }
        self.manifest = Some(manifest);
        Ok(())
    }

    fn read_manifest(&mut self, path: &Path) -> Option<Manifest> {
        let mut refuse = |code, message| {
            self.find(code, MANIFEST_NAME, "", message);
            None
        };
        if !path.exists() {
            return refuse(
                "PACK_MANIFEST_MISSING",
                "every pack has one at its root".to_owned(),
            );
        }
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                return refuse(
                    "PACK_MANIFEST_UNREADABLE",
                    format!("cannot be read: {error}"),
                );
            }
        };
        let value = match json::parse(&text) {
            Ok(value) => value,
            Err(error) => {
                return refuse(
                    "PACK_MANIFEST_INVALID",
                    format!("is not valid JSON: {error}"),
                );
            }
        };
        let mut report = |path: &str, message: String| {
            self.find("PACK_MANIFEST_INVALID", MANIFEST_NAME, path, message);
        };
        manifest::parse(&value, &mut report)
    }

    /// The problems below `base`, which the pack calls `root`.
    fn discover(&mut self, base: &Path, root: &str) -> Result<Vec<Problem>> {
        let mut problems = Vec::new();
        for category in directory_names(base)? {
            for name in directory_names(&base.join(&category))? {
                let directory = base.join(&category).join(&name);
                let path = directory.join("metadata.json");
                if !path.exists() {
                    continue;
                }
                let label = format!("{root}/{category}/{name}/metadata.json");
                let text = fs::read_to_string(&path);
                let value = text
                    .map_err(|error| format!("cannot be read: {error}"))
                    .and_then(|text| {
                        json::parse(&text).map_err(|error| format!("is not valid JSON: {error}"))
                    });
                let metadata = match value {
                    Ok(Value::Object(metadata)) => metadata,
                    Ok(_) => {
                        self.find(METADATA, &label, "", "must be a JSON object");
                        continue;
                    }
                    Err(message) => {
                        self.find(METADATA, &label, "", message);
                        continue;
                    }
                };
                let id = metadata.get("id").and_then(Value::as_str);
                let Some(id) = id.filter(|id| !id.is_empty()).map(str::to_owned) else {
                    self.find(METADATA, &label, "id", "id must be a non-empty string");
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

    /// Lists the IDs, and every problem that takes the one of another.
    fn name(&mut self, problems: &[Problem]) {
        let mut owners: BTreeMap<&str, &str> = BTreeMap::new();
        for problem in problems {
            if let Some(owner) = owners.get(problem.id.as_str()) {
                let message = format!("problem id '{}' is already used by {owner}", problem.id);
                self.find("PACK_DUPLICATE_PROBLEM_ID", &problem.label, "id", message);
            } else {
                owners.insert(&problem.id, &problem.label);
            }
        }
        self.problem_ids = owners.into_keys().map(str::to_owned).collect();
    }
}

const METADATA: &str = "PROBLEM_METADATA_INVALID";

#[derive(Debug)]
struct Problem {
    id: String,
    directory: PathBuf,
    /// The pack-relative metadata path.
    label: String,
    metadata: Map<String, Value>,
}

impl Problem {
    fn check(&self, pack: &Path, manifest: &Manifest, inspection: &mut Inspection) {
        let mut find = |code, path: &str, message: String| {
            inspection.find(code, &self.label, path, message);
        };
        sections::check(&self.metadata, &mut |path, message| {
            find(METADATA, path, message);
        });
        let targets = match runtime::targets(&self.metadata) {
            Ok(targets) => targets,
            Err(message) => return find(METADATA, "runtime", message),
        };
        for (index, target) in targets.iter().enumerate() {
            let entry = &target.entry;
            let path = match (&target.id, self.metadata.get("runtime")) {
                (Some(_), _) => format!("runtime.targets[{index}].entry"),
                (None, Some(Value::Object(_))) => "runtime.entry".to_owned(),
                (None, _) => "cfnTemplate".to_owned(),
            };
            match inside(&self.directory, entry, pack) {
                None => find(
                    "PACK_ARTIFACT_TRAVERSAL",
                    &path,
                    format!("artifact '{entry}' leads out of the pack"),
                ),
                Some(artifact) if !is_deployable(&artifact) => find(
                    "PACK_ARTIFACT_MISSING",
                    &path,
                    format!("artifact '{entry}' was not found in the pack"),
                ),
                Some(_) => {}
            }
            let (provider, engine) = (&target.provider, &target.engine);
            if !manifest.declares(provider, engine) {
                find(
                    "RUNTIME_MISMATCH",
                    "runtime",
                    format!(
                        "runtime '{provider}/{engine}' is not in the manifest's requiredRuntimes"
                    ),
                );
            }
        }
    }
}

/// `relative` below `base`, unless it leaves `boundary`, also through a link. It need not exist.
fn inside(base: &Path, relative: &str, boundary: &Path) -> Option<PathBuf> {
    let absolute = relative.starts_with('/') || Path::new(relative).is_absolute();
    let climbs = relative.split(['/', '\\']).any(|segment| segment == "..");
    if relative.is_empty() || absolute || climbs {
        return None;
    }
    let path = base.join(relative);
    let existing = path.ancestors().find(|ancestor| ancestor.exists())?;
    let real = fs::canonicalize(existing).ok()?;
    real.starts_with(fs::canonicalize(boundary).ok()?)
        .then_some(path)
}

/// A file or directory of a problem that `relative` names, unless it is outside of the problem.
pub fn problem_file(directory: &Path, relative: &str) -> Option<PathBuf> {
    inside(directory, relative, directory).filter(|path| path.exists())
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
