//! Copying an organizer's own directory, without following links or running anything in it.

use std::fs;
use std::path::Path;

use regex::Regex;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::io_fault;
use crate::permissions::executable_files;
use crate::source::pattern;

/// What the copy of a directory holds and lacks.
pub(crate) struct Copied {
    pub executables: Vec<String>,
    /// Files and directories that stayed behind because of a name like a credential's.
    pub withheld: Vec<String>,
}

/// Copies author content below `source`.
pub(crate) fn copy_local_catalog(
    source: &Path,
    destination: &Path,
    store: &Path,
) -> Result<Copied> {
    let root = fs::symlink_metadata(source).map_err(io_fault("inspect", source))?;
    if !root.is_dir() {
        fail!("Local catalog path must be an unlinked directory");
    }
    let canonical = fs::canonicalize(source).map_err(io_fault("resolve", source))?;
    let store = fs::canonicalize(store).map_err(io_fault("resolve", store))?;
    let excluded = Exclusions::new()?;
    let mut withheld = Vec::new();
    let mut pending = vec![(canonical.clone(), destination.to_owned())];
    while let Some((from, to)) = pending.pop() {
        if from == store {
            fail!("Local catalog path must not contain the catalog store");
        }
        for entry in fs::read_dir(&from).map_err(io_fault("list", &from))? {
            let entry = entry.map_err(io_fault("list", &from))?;
            let path = entry.path();
            let Ok(name) = entry.file_name().into_string() else {
                fail!("Catalog file name is not UTF-8: {}", path.display());
            };
            if excluded.trees.is_match(&name) {
                continue;
            }
            if excluded.credentials.is_match(&name) {
                let below = path.strip_prefix(&canonical).unwrap_or(&path);
                withheld.push(below.display().to_string());
                continue;
            }
            let kind = entry.file_type().map_err(io_fault("inspect", &path))?;
            let target = to.join(&name);
            if kind.is_symlink() {
                fail!("Local catalog contains a symbolic link");
            } else if kind.is_dir() {
                fs::create_dir(&target).map_err(io_fault("create", &target))?;
                pending.push((path, target));
            } else if kind.is_file() {
                fs::copy(&path, &target).map_err(io_fault("copy", &path))?;
            } else {
                fail!("Local catalog contains an unsupported file");
            }
        }
    }
    withheld.sort();
    Ok(Copied {
        executables: executable_files(&crate::digest::source_files(destination)?)?,
        withheld,
    })
}

/// Local configuration, credentials and build or dependency trees stay on the author's disk.
struct Exclusions {
    trees: Regex,
    credentials: Regex,
}

impl Exclusions {
    fn new() -> Result<Self> {
        let credentials = [
            r"(?i)^(?:credentials?|secrets?)(?:[._-]|$)",
            r"(?i)\.(?:pem|key|p12|pfx|kdbx)$",
            r"^id_(?:rsa|dsa|ecdsa|ed25519)(?:\.|$)",
        ];
        Ok(Self {
            trees: pattern(r"^\.|^(?:node_modules|dist|coverage)$")?,
            credentials: pattern(&credentials.join("|"))?,
        })
    }
}
