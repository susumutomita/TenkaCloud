//! Acquisition: every source is fetched, validated and stored before the selection changes.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;

use tempfile::TempDir;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use crate::digest::compute_content_digest;
use crate::git::{GitRemote, HttpsGit};
use crate::io_fault;
use crate::local::{Copied, copy_local_catalog};
use crate::permissions::{restore_source_permissions, seal_source_permissions};
use crate::problems::{directory_name, problem_directories};
use crate::schema::validated_problems_root;
use crate::source::{CatalogLock, GitRequest, LocalSource, Revision, Selection, Source, from_json};
use crate::store::{CatalogStore, Snapshot, resolve, verify_directory};

/// One selected edition and how many problems it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub revision: Revision,
    pub problem_count: usize,
    /// What a directory of this machine kept to itself because of a name like a credential's.
    pub withheld: Vec<String>,
}

/// Why an acquisition stopped. `Display` may contain addresses and file contents: use
/// [`crate::import_catalog`] for text an organizer's terminal may show.
#[derive(Debug)]
pub enum AcquisitionError {
    /// The message names only the store's own lock, so it may be printed as is.
    Active(String),
    Source {
        source: Box<Source>,
        /// Counted from one, in selection order.
        number: usize,
        cause: Fault,
    },
    Other(Fault),
}

impl fmt::Display for AcquisitionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Active(message) => formatter.write_str(message),
            Self::Source { cause, .. } => cause.fmt(formatter),
            Self::Other(fault) => fault.fmt(formatter),
        }
    }
}

impl std::error::Error for AcquisitionError {}

impl From<Fault> for AcquisitionError {
    fn from(fault: Fault) -> Self {
        Self::Other(fault)
    }
}

impl From<AcquisitionError> for Fault {
    fn from(error: AcquisitionError) -> Self {
        match error {
            AcquisitionError::Other(fault) => fault,
            error => Self::Internal(error.to_string()),
        }
    }
}

type Acquired = std::result::Result<Vec<Imported>, AcquisitionError>;

impl Selection {
    /// Reads acquisition settings; relative local paths are relative to the file itself.
    pub fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(io_fault("read", path))?;
        let mut selection: Self = from_json(&text, "Invalid catalog sources")?;
        let base = path.parent().unwrap_or(Path::new("."));
        for source in &mut selection.sources {
            if let Source::Local(local) = source {
                local.path = path_text(&resolve(base, Path::new(&local.path))?)?;
            }
        }
        Ok(selection)
    }

    /// The catalog in a directory of this machine.
    pub fn directory(path: &Path) -> Result<Self> {
        let source = serde_json::json!({ "path": path_text(path)? });
        let settings = serde_json::json!({ "schemaVersion": 1, "sources": [source] });
        from_json(&settings.to_string(), "Invalid catalog sources")
    }
}

impl CatalogStore {
    /// Acquires `selection` over HTTPS or from local directories. Blocks for the whole download.
    pub fn download(&self, selection: &Selection) -> Acquired {
        self.download_with(selection, &HttpsGit)
    }

    pub fn download_with(&self, selection: &Selection, git: &dyn GitRemote) -> Acquired {
        self.mutate(|| {
            let mut revisions = Vec::new();
            let mut withheld = Vec::new();
            for (index, source) in selection.sources.iter().enumerate() {
                let acquired = match source {
                    Source::Git(_) => self
                        .git_revision(source, git)
                        .map(|revision| (revision, Vec::new())),
                    Source::Local(local) => self.local_revision(local),
                };
                let (revision, names) = acquired.map_err(|cause| AcquisitionError::Source {
                    source: Box::new(source.clone()),
                    number: index + 1,
                    cause,
                })?;
                revisions.push(revision);
                withheld.push(names);
            }
            let mut imported = self.select(revisions)?;
            for (item, names) in imported.iter_mut().zip(withheld) {
                item.withheld = names;
            }
            Ok(imported)
        })
    }

    fn git_revision(&self, source: &Source, git: &dyn GitRemote) -> Result<Revision> {
        let Source::Git(selected) = source else {
            fail!("Expected a Git catalog source");
        };
        let commit = git.resolve(&selected.url, &selected.reference)?;
        let request = GitRequest::new(&selected.url, &commit, selected.subdir.as_deref())?;
        let staging = self.staging()?;
        let executables = git.fetch(&request, staging.path())?;
        let (digest, root) = self.accept(staging, executables)?;
        Revision::new(source, request.commit, digest, &root)
    }

    fn local_revision(&self, source: &LocalSource) -> Result<(Revision, Vec<String>)> {
        let path = resolve(Path::new("."), Path::new(&source.path))?;
        let staging = self.staging()?;
        let Copied {
            executables,
            withheld,
        } = copy_local_catalog(&path, staging.path(), self.directory())?;
        let (digest, root) = self.accept(staging, executables)?;
        let source = Source::Local(LocalSource {
            path: path_text(&path)?,
            code: source.code,
        });
        let revision = Revision::new(&source, digest[..40].to_owned(), digest, &root)?;
        Ok((revision, withheld))
    }

    /// A private directory on the store's own file system, so accepting it is one rename.
    pub(crate) fn staging(&self) -> Result<TempDir> {
        let parent = self.snapshots();
        fs::create_dir_all(&parent).map_err(io_fault("create", &parent))?;
        tempfile::Builder::new()
            .prefix(".incoming-")
            .tempdir_in(&parent)
            .map_err(io_fault("create a directory in", &parent))
    }

    /// Validates acquired bytes, seals their modes and stores them under their digest.
    fn accept(&self, staging: TempDir, executables: Vec<String>) -> Result<(String, String)> {
        let root = validated_problems_root(staging.path())?;
        seal_source_permissions(staging.path(), executables)?;
        let digest = compute_content_digest(staging.path())?;
        self.keep(staging.path(), &digest)?;
        Ok((digest, root))
    }

    /// Moves a verified tree into place, or verifies the identical edition already there.
    pub(crate) fn keep(&self, tree: &Path, digest: &str) -> Result<()> {
        let destination = self.snapshot_directory(digest);
        if fs::symlink_metadata(&destination).is_ok() {
            return verify_directory(&destination, digest);
        }
        restore_source_permissions(tree)?;
        fs::rename(tree, &destination).map_err(io_fault("store the snapshot in", &destination))
    }

    /// Refuses conflicting problem IDs, then replaces the selection atomically.
    pub(crate) fn select(&self, revisions: Vec<Revision>) -> Result<Vec<Imported>> {
        let mut ids = BTreeSet::new();
        let mut imported = Vec::new();
        for revision in &revisions {
            let Snapshot { problem_root, .. } = self.locate(revision.clone())?;
            let directories = problem_directories(&problem_root)?;
            for directory in &directories {
                let id = directory_name(directory);
                if !ids.insert(id.to_owned()) {
                    fail!("Duplicate catalog problem ID: {id}");
                }
            }
            imported.push(Imported {
                revision: revision.clone(),
                problem_count: directories.len(),
                withheld: Vec::new(),
            });
        }
        let previous = match self.is_selected() {
            true => Some(self.selection()?),
            false => None,
        };
        let lock = CatalogLock::succeeding(previous, revisions);
        let text = format!("{}\n", serde_json::to_string_pretty(&lock)?);
        let transaction = tempfile::Builder::new()
            .prefix(".selection-")
            .tempdir_in(self.directory())
            .map_err(io_fault("create a directory in", self.directory()))?;
        let temporary = transaction.path().join("selected.json");
        fs::write(&temporary, text).map_err(io_fault("write", &temporary))?;
        let path = self.selection_path();
        fs::rename(&temporary, &path).map_err(io_fault("replace", &path))?;
        Ok(imported)
    }
}

fn path_text(path: &Path) -> Result<String> {
    match path.to_str() {
        Some(text) => Ok(text.to_owned()),
        None => fail!("Local catalog path is not UTF-8"),
    }
}
