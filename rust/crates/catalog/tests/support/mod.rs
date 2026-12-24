//! Catalog trees built from the repository's own fixtures, and a Git remote that needs no network.
#![allow(dead_code, reason = "each test binary uses a part of this module")]

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;
use tenkacloud_catalog::git::{GitRemote, GitRequest};
use tenkacloud_catalog::{CatalogStore, Selection};
use tenkacloud_core::error::Result;

pub const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scripts/problem-pack/test/fixtures")
        .canonicalize()
        .unwrap()
}

pub fn directory() -> TempDir {
    tempfile::tempdir().unwrap()
}

pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A minimal problem the metadata schema accepts.
pub fn problem_in(root: &Path, category: &str, id: &str) -> PathBuf {
    let path = root.join(category).join(id);
    let metadata = json!({
        "$schema": "../../SCHEMA.json", "id": id, "name": id, "category": "Challenge",
        "status": "ready", "difficulty": 1, "estimatedDuration": "10 min",
        "shortDescription": "Fixture", "description": "Fixture", "exposedPorts": [{ "port": 80, "name": "web" }], "learningGoals": ["Learn"], "tags": ["fixture"],
        "cfnTemplate": "template.yaml",
        "scoring": { "kind": "flag", "flagOutputKey": "Flag", "points": 10 },
    });
    write(path.join("metadata.json"), metadata.to_string());
    write(path.join("README.md"), "# Fixture\n");
    write(path.join("README.ja.md"), "# Fixture\n");
    write(path.join("template.yaml"), "Resources: {}\n");
    path
}

pub fn problem(root: &Path, id: &str) -> PathBuf {
    problem_in(root, "challenges", id)
}

/// The catalog `prepare-ci-catalog.ts` builds from the committed fixtures.
pub fn ci_catalog(destination: &Path) {
    unpack(&fixtures().join("ci-catalog/current"), destination);
    for category in ["challenges", "battles"] {
        for entry in fs::read_dir(destination.join(category)).unwrap() {
            let entry = entry.unwrap();
            let id = entry.file_name().into_string().unwrap();
            for name in ["README.md", "README.ja.md"] {
                let text = format!("# {id}\n\nPlatform test fixture.\n");
                write(entry.path().join(name), text);
            }
        }
    }
}

fn unpack(source: &Path, destination: &Path) {
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_dir() {
            unpack(&entry.path(), &destination.join(name));
        } else if let Some(name) = name.strip_suffix(".fixture") {
            write(destination.join(name), fs::read(entry.path()).unwrap());
        }
    }
}

pub fn copy(source: &Path, destination: &Path) {
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            write(target, fs::read(entry.path()).unwrap());
        }
    }
}

pub fn edit_json(path: impl AsRef<Path>, edit: impl FnOnce(&mut Value)) {
    let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut value);
    fs::write(path, value.to_string()).unwrap();
}

type Fill = Box<dyn Fn(&GitRequest, &Path) -> Result<Vec<String>>>;

/// Resolves every ref to `commit` and writes whatever `fill` writes.
pub struct Remote {
    pub commit: RefCell<String>,
    pub fetched: RefCell<Vec<GitRequest>>,
    fill: Fill,
}

impl Remote {
    pub fn new(fill: impl Fn(&GitRequest, &Path) -> Result<Vec<String>> + 'static) -> Self {
        Self {
            commit: RefCell::new(COMMIT.to_owned()),
            fetched: RefCell::default(),
            fill: Box::new(fill),
        }
    }
    /// Serves one problem named after the repository.
    pub fn named() -> Self {
        Self::new(|request, destination| {
            let name = request.url.path().trim_start_matches('/');
            let path = problem(destination, name.trim_end_matches(".git"));
            write(path.join(".runtime-input"), "hidden but pinned input");
            write(destination.join("shared.txt"), &request.commit);
            Ok(Vec::new())
        })
    }
    pub fn writing(fill: impl Fn(&Path) + 'static) -> Self {
        Self::new(move |_, destination| {
            fill(destination);
            Ok(Vec::new())
        })
    }
}

impl GitRemote for Remote {
    fn resolve(&self, _: &str, _: &str) -> Result<String> {
        Ok(self.commit.borrow().clone())
    }
    fn fetch(&self, request: &GitRequest, destination: &Path) -> Result<Vec<String>> {
        self.fetched.borrow_mut().push(request.clone());
        (self.fill)(request, destination)
    }
}

/// A store below a temporary root, and the settings it acquires.
pub struct Fixture {
    pub root: TempDir,
    pub store: CatalogStore,
}

impl Fixture {
    pub fn new() -> Self {
        let root = directory();
        let store = CatalogStore::below(root.path()).unwrap();
        Self { root, store }
    }
    pub fn selected(&self) -> String {
        fs::read_to_string(self.store.selection_path()).unwrap()
    }
    pub fn select(&self, settings: &Value, remote: &Remote) -> std::result::Result<(), String> {
        let path = self.root.path().join("catalog-sources.json");
        fs::write(&path, settings.to_string()).unwrap();
        let selection = Selection::read(&path).map_err(|error| error.to_string())?;
        let imported = self.store.download_with(&selection, remote);
        imported.map(|_| ()).map_err(|error| error.to_string())
    }
    pub fn problems(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for snapshot in self.store.selected().unwrap() {
            for path in tenkacloud_catalog::problem_directories(&snapshot.problem_root).unwrap() {
                ids.push(path.file_name().unwrap().to_str().unwrap().to_owned());
            }
        }
        ids
    }
}

pub fn git(ids: &[&str]) -> Value {
    let source =
        |id: &&str| json!({ "url": format!("https://example.invalid/{id}.git"), "ref": "main" });
    json!({ "schemaVersion": 1, "sources": ids.iter().map(source).collect::<Vec<_>>() })
}

pub fn local(paths: &[&Path]) -> Value {
    let source = |path: &&Path| json!({ "path": path });
    json!({ "schemaVersion": 1, "sources": paths.iter().map(source).collect::<Vec<_>>() })
}
