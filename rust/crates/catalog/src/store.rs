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
use crate::source::{CatalogLock, Revision, from_json};

/// A verified edition. Paths are absolute because event definitions keep them.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub revision: Revision,
    pub directory: PathBuf,
    /// Where `challenges/` and `battles/` are.
    pub problem_root: PathBuf,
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
        from_json(&self.selection_text()?, "Invalid catalog selection")
    }

    /// Whether exactly the editions of `selection` are selected, in the same order.
    pub fn selects(&self, selection: &str) -> Result<bool> {
        let digests = |lock: CatalogLock| -> Vec<String> {
            let sources = lock.sources.iter();
            sources.map(|item| item.digest().to_owned()).collect()
        };
        let expected = from_json(selection, "Invalid catalog selection")?;
        Ok(digests(self.selection()?) == digests(expected))
    }

    /// Verifies every selected edition against its digest and restores its file modes.
    pub fn selected(&self) -> Result<Vec<Snapshot>> {
        let sources = self.selection()?.sources;
        sources.into_iter().map(|item| self.verify(item)).collect()
    }
    /// Selected editions, then the ones kept for events created from earlier selections.
    pub fn retained(&self) -> Result<Vec<Snapshot>> {
        let all = self.selection()?.all();
        all.into_iter().map(|item| self.verify(item)).collect()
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
    let metadata = fs::symlink_metadata(directory).map_err(io_fault("inspect", directory))?;
    if !metadata.is_dir() {
        fail!("Catalog snapshot must be an unlinked directory");
    }
    if compute_content_digest(directory)? != digest {
        fail!("Catalog snapshot digest mismatch");
    }
    restore_source_permissions(directory)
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
