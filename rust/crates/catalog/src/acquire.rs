//! Acquisition: every source is fetched, validated and stored before the selection changes.

use std::collections::BTreeMap;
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
use crate::source::{CatalogLock, GitRequest, LocalSource, Revision, Selection, Source, from_json};
use crate::store::{CatalogStore, Snapshot, resolve, verify_directory};
use crate::{Finding, OfferCheck, schema::inspect_tree};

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
    /// All rejected sources, numbered in selection order.
    Problems(Vec<(usize, Vec<Finding>)>),
    Other(Fault),
}

impl fmt::Display for AcquisitionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Active(message) => formatter.write_str(message),
            Self::Source { cause, .. } => cause.fmt(formatter),
            Self::Problems(groups) => {
                for (index, (number, findings)) in groups.iter().enumerate() {
                    if index > 0 {
                        writeln!(formatter)?;
                    }
                    write!(
                        formatter,
                        "Source {number} cannot be used. Findings: {}.",
                        findings.len()
                    )?;
                    for finding in findings {
                        write!(
                            formatter,
                            "\n  [{}] {}\n      {}",
                            finding.code,
                            finding.place(),
                            finding.message
                        )?;
                    }
                }
                write!(
                    formatter,
                    "\nCheck again with: tenkacloud pack validate <directory>"
                )
            }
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

/// Track the first source of each directory ID, including in rejected sources.
#[derive(Default)]
struct ProblemIds(BTreeMap<String, usize>);

impl ProblemIds {
    fn check(
        &mut self,
        number: usize,
        root: &str,
        directories: &[std::path::PathBuf],
        findings: &mut Vec<Finding>,
    ) {
        for directory in directories {
            let id = directory_name(directory);
            let owner = *self.0.entry(id.to_owned()).or_insert(number);
            if owner != number {
                let category = directory.parent().map(directory_name).unwrap_or_default();
                let file = Path::new(root)
                    .join(category)
                    .join(id)
                    .join("metadata.json");
                let message = format!(
                    "Duplicate catalog problem ID: {id}. Sources {owner} and {number} both use it. Rename one directory and its id."
                );
                findings.push(Finding {
                    file: file.display().to_string(),
                    path: "id".into(),
                    code: "PROBLEM_ID_TAKEN",
                    message,
                });
            }
        }
    }
}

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
        self.download_checked(selection, git, None, false)
    }

    pub fn download_for_host(&self, selection: &Selection, check: OfferCheck) -> Acquired {
        self.download_checked(selection, &HttpsGit, Some(check), false)
    }

    /// Add to the selected editions without fetching their sources again. The new
    /// selection is published only after checking IDs against every earlier edition.
    pub fn append_for_host(&self, selection: &Selection, check: OfferCheck) -> Acquired {
        self.download_checked(selection, &HttpsGit, Some(check), true)
    }

    fn download_checked(
        &self,
        selection: &Selection,
        git: &dyn GitRemote,
        check: Option<OfferCheck>,
        append: bool,
    ) -> Acquired {
        self.mutate(|| {
            let mut imported = Vec::new();
            let mut ids = ProblemIds::default();
            let mut rejected = Vec::new();
            // Sources keep the numbers that `pack list` shows.
            let earlier = match append {
                true => self.selection()?.sources.len(),
                false => 0,
            };
            for (index, source) in selection.sources.iter().enumerate() {
                let number = earlier + index + 1;
                let failure = |cause| AcquisitionError::Source {
                    source: Box::new(source.clone()),
                    number,
                    cause,
                };
                let staging = self.staging().map_err(failure)?;
                let (source, commit, copied) = self
                    .fetch_source(source, git, staging.path())
                    .map_err(failure)?;
                let (mut report, root, directories) =
                    inspect_tree(staging.path(), check).map_err(failure)?;
                // A broken sibling must not hide a duplicate in another source.
                ids.check(number, &root, &directories, &mut report.findings);
                if !report.findings.is_empty() {
                    rejected.push((number, report.findings));
                    continue;
                }
                let digest = self.accept(staging, copied.executables).map_err(failure)?;
                let commit = commit.unwrap_or_else(|| digest[..40].to_owned());
                let revision = Revision::new(&source, commit, digest, &root).map_err(failure)?;
                imported.push(Imported {
                    revision,
                    problem_count: directories.len(),
                    withheld: copied.withheld,
                });
            }
            if !rejected.is_empty() {
                return Err(AcquisitionError::Problems(rejected));
            }
            if append {
                let mut revisions = self.selection()?.sources;
                revisions.extend(imported.iter().map(|item| item.revision.clone()));
                self.select(revisions)?;
                Ok(imported)
            } else {
                self.activate(imported)
            }
        })
    }

    fn fetch_source(
        &self,
        source: &Source,
        git: &dyn GitRemote,
        stage: &Path,
    ) -> Result<(Source, Option<String>, Copied)> {
        match source {
            Source::Git(selected) => {
                let commit = git.resolve(&selected.url, &selected.reference)?;
                let request = GitRequest::new(&selected.url, &commit, selected.subdir.as_deref())?;
                let executables = git.fetch(&request, stage)?;
                Ok((
                    source.clone(),
                    Some(request.commit),
                    Copied {
                        executables,
                        withheld: Vec::new(),
                    },
                ))
            }
            Source::Local(local) => {
                let path = resolve(Path::new("."), Path::new(&local.path))?;
                let copied = copy_local_catalog(&path, stage, self.directory())?;
                let source = Source::Local(LocalSource {
                    path: path_text(&path)?,
                    code: local.code,
                });
                Ok((source, None, copied))
            }
        }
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
    fn accept(&self, staging: TempDir, executables: Vec<String>) -> Result<String> {
        seal_source_permissions(staging.path(), executables)?;
        let digest = compute_content_digest(staging.path())?;
        self.keep(staging.path(), &digest)?;
        Ok(digest)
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
    pub(crate) fn select(&self, revisions: Vec<Revision>) -> Acquired {
        let mut ids = ProblemIds::default();
        let mut conflicts = Vec::new();
        let mut imported = Vec::new();
        for (index, revision) in revisions.into_iter().enumerate() {
            let Snapshot { problem_root, .. } = self.locate(revision.clone())?;
            let directories = problem_directories(&problem_root)?;
            let number = index + 1;
            let mut findings = Vec::new();
            ids.check(
                number,
                revision.problems_root(),
                &directories,
                &mut findings,
            );
            if !findings.is_empty() {
                conflicts.push((number, findings));
            }
            imported.push(Imported {
                revision,
                problem_count: directories.len(),
                withheld: Vec::new(),
            });
        }
        if !conflicts.is_empty() {
            return Err(AcquisitionError::Problems(conflicts));
        }
        self.activate(imported)
    }

    /// Replace the selection only after checking all sources together.
    fn activate(&self, imported: Vec<Imported>) -> Acquired {
        let revisions = imported.iter().map(|item| item.revision.clone()).collect();
        let previous = match self.is_selected() {
            true => Some(self.selection()?),
            false => None,
        };
        let lock = CatalogLock::succeeding(previous, revisions);
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&lock).map_err(Fault::from)?
        );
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
