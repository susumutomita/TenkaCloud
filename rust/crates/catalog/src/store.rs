//! The on-disk catalog store: immutable snapshots and the selection naming them.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use crate::acquire::AcquisitionError;
use crate::digest::compute_content_digest;
use crate::io_fault;
use crate::permissions::restore_source_permissions;
use crate::source::{CatalogLock, Revision};

/// The script with everything that a problem shows participants beside the pages of the platform.
/// It exports one function for each slot of its dashboard.
const PANELS: &str = "portal/panels.js";
/// The script with the rules that the teams of a problem play together by.
const PLUGIN: &str = "coordination/plugin.js";

/// A verified edition. Paths are absolute because event definitions keep them.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub revision: Revision,
    pub directory: PathBuf,
    /// Where `challenges/` and `battles/` are.
    pub problem_root: PathBuf,
}

impl Snapshot {
    /// The rules that the teams of a problem play together by, or why they cannot be used.
    pub fn rules(&self, problem: &Path) -> Result<PathBuf> {
        if !self.revision.code() {
            fail!(
                "its catalog may not run code here: whoever trusts it adds it with tenkacloud pack add --allow-code, or writes \"code\": true into its entry of catalog-sources.json"
            );
        }
        let script = problem.join(PLUGIN);
        if !script.is_file() {
            fail!("it has no finished {PLUGIN}; the tools of its catalog write that file");
        }
        Ok(script)
    }

    /// What a problem shows participants beside its texts.
    pub fn shown(&self, problem: &Path) -> Shown {
        let id = problem.file_name().unwrap_or_default().to_string_lossy();
        let edition = self.revision.digest();
        let shown = |name: &str, ending: &str| {
            let file = problem.join(name);
            let address = format!("/assets/problems/{edition}/{id}{ending}");
            file.is_file().then_some(Asset { address, file })
        };
        Shown {
            panels: shown(PANELS, ".js").filter(|_| self.revision.code()),
            diagram: shown("diagram.svg", ".svg"),
            english_diagram: shown("diagram.en.svg", ".en.svg"),
        }
    }
}

/// A file of a problem that browsers get as it is. The address names the edition, so a pinned
/// event keeps its own version.
#[derive(Debug, Clone)]
pub struct Asset {
    pub address: String,
    pub file: PathBuf,
}

/// The files of one problem that browsers get.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    /// Only of catalogs that may run code.
    pub panels: Option<Asset>,
    pub diagram: Option<Asset>,
    pub english_diagram: Option<Asset>,
}

impl Shown {
    pub fn assets(self) -> impl Iterator<Item = Asset> {
        let all = [self.panels, self.diagram, self.english_diagram];
        all.into_iter().flatten()
    }
}

#[derive(Debug, Clone)]
pub struct CatalogStore {
    directory: PathBuf,
}

impl CatalogStore {
    /// The store of a repository checkout or data location: `<root>/.tenkacloud/catalog-store`.
    pub fn below(root: &Path) -> Result<Self> {
        Self::at(&root.join(".tenkacloud/catalog-store"))
    }
    /// The store in `directory`, which must be named `catalog-store`: saved events and the public
    /// projection recognise editions by that part of their path.
    pub fn at(directory: &Path) -> Result<Self> {
        let directory = resolve(directory, Path::new(""))?;
        if directory.file_name() != Some("catalog-store".as_ref()) {
            fail!(
                "A catalog store directory must be named catalog-store: {}",
                directory.display()
            );
        }
        Ok(Self { directory })
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub(crate) fn snapshots(&self) -> PathBuf {
        self.directory.join("snapshots")
    }
    pub fn snapshot_directory(&self, digest: &str) -> PathBuf {
        self.snapshots().join(digest)
    }
    pub fn selection_path(&self) -> PathBuf {
        self.directory.join("selected.json")
    }
    pub fn is_selected(&self) -> bool {
        self.selection_path().exists()
    }

    /// The exact text of the selection, which also identifies builds made from it.
    pub fn selection_text(&self) -> Result<String> {
        let path = self.selection_path();
        fs::read_to_string(&path).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                return Fault::internal(
                    "No downloaded problem catalog is selected. Configure the repository URL and branch in catalog-sources.json, then run `tenkacloud start`.",
                );
            }
            io_fault("read", &path)(error)
        })
    }
    pub fn selection(&self) -> Result<CatalogLock> {
        CatalogLock::parse(&self.selection_text()?)
    }

    /// Whether exactly the editions of `selection` are selected, in the same order and with the
    /// same permission to run code.
    pub fn selects(&self, selection: &str) -> Result<bool> {
        let editions = |lock: CatalogLock| -> Vec<(String, bool)> {
            let sources = lock.sources.iter();
            let edition = |item: &Revision| (item.digest().to_owned(), item.code());
            sources.map(edition).collect()
        };
        Ok(editions(self.selection()?) == editions(CatalogLock::parse(selection)?))
    }

    /// Verifies every selected edition against its digest and restores its file modes.
    pub fn selected(&self) -> Result<Vec<Snapshot>> {
        let sources = self.selection()?.sources;
        sources.into_iter().map(|item| self.verify(item)).collect()
    }
    /// Selected editions, then the ones kept for events created from earlier selections. Each may
    /// run what it could run in any of them, so new events need [`CatalogLock::sources`].
    pub fn retained(&self) -> Result<Vec<Snapshot>> {
        let all = self.selection()?.all();
        all.into_iter().map(|item| self.verify(item)).collect()
    }

    /// The same editions of a store that is not this process's own, whose files stay as they are:
    /// it may lie where nobody can change them. Whoever runs one of them restores its mode.
    pub fn provided(&self) -> Result<Vec<Snapshot>> {
        let provided = self.selection()?.all().into_iter().map(|revision| {
            let directory = self.snapshot_directory(revision.digest());
            verify_content(&directory, revision.digest())?;
            self.locate(revision)
        });
        provided.collect()
    }

    fn verify(&self, revision: Revision) -> Result<Snapshot> {
        verify_directory(
            &self.snapshot_directory(revision.digest()),
            revision.digest(),
        )?;
        self.locate(revision)
    }

    /// Paths of an edition whose digest was just verified.
    pub(crate) fn locate(&self, revision: Revision) -> Result<Snapshot> {
        let directory = self.snapshot_directory(revision.digest());
        let problem_root = match revision.problems_root() {
            "." => directory.clone(),
            root => directory.join(root),
        };
        // The digest walk refused every link, so a lexically plain path cannot leave the snapshot.
        if !problem_root.is_dir() {
            fail!("Invalid problems root");
        }
        Ok(Snapshot {
            revision,
            directory,
            problem_root,
        })
    }

    /// Runs one change at a time; a second process is refused instead of waiting.
    pub(crate) fn mutate<T>(
        &self,
        operation: impl FnOnce() -> std::result::Result<T, AcquisitionError>,
    ) -> std::result::Result<T, AcquisitionError> {
        fs::create_dir_all(self.snapshots()).map_err(io_fault("create", &self.snapshots()))?;
        let path = self.directory.join("mutation.lock");
        fs::create_dir(&path).map_err(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                return AcquisitionError::Active(format!(
                    "Another catalog operation is active. If no other start or catalog download is running, an interrupted run left {} behind; remove that directory and retry.",
                    path.display()
                ));
            }
            io_fault("create", &path)(error).into()
        })?;
        let _lock = MutationLock(path);
        operation()
    }
}

struct MutationLock(PathBuf);

impl Drop for MutationLock {
    fn drop(&mut self) {
        // A leftover lock is reported by the next operation, with its path and remedy.
        let _ = fs::remove_dir(&self.0);
    }
}

pub(crate) fn verify_directory(directory: &Path, digest: &str) -> Result<()> {
    verify_content(directory, digest)?;
    restore_source_permissions(directory)
}

fn verify_content(directory: &Path, digest: &str) -> Result<()> {
    let metadata = fs::symlink_metadata(directory).map_err(io_fault("inspect", directory))?;
    if !metadata.is_dir() {
        fail!("Catalog snapshot must be an unlinked directory");
    }
    if compute_content_digest(directory)? != digest {
        fail!("Catalog snapshot digest mismatch");
    }
    Ok(())
}

/// An absolute path without `.` or `..`, resolved without touching links.
pub(crate) fn resolve(base: &Path, path: &Path) -> Result<PathBuf> {
    let joined = base.join(path);
    let absolute = std::path::absolute(&joined).map_err(io_fault("resolve", &joined))?;
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            component => result.push(component),
        }
    }
    Ok(result)
}
