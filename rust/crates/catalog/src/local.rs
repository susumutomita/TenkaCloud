//! Copying an organizer's own directory, without following links or running anything in it.

use std::fs;
use std::path::Path;

use regex::Regex;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::io_fault;
use crate::permissions::executable_files;
use crate::source::pattern;

/// Copies author content below `source` and returns the executable files among it.
pub(crate) fn copy_local_catalog(
    source: &Path,
    destination: &Path,
    store: &Path,
) -> Result<Vec<String>> {
    let root = fs::symlink_metadata(source).map_err(io_fault("inspect", source))?;
    if !root.is_dir() {
        fail!("Local catalog path must be an unlinked directory");
    }
    let canonical = fs::canonicalize(source).map_err(io_fault("resolve", source))?;
    let store = fs::canonicalize(store).map_err(io_fault("resolve", store))?;
    let excluded = Exclusions::new()?;
    let mut pending = vec![(canonical, destination.to_owned())];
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
            if excluded.matches(&name) {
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
    executable_files(&crate::digest::source_files(destination)?)
}

/// Local configuration, credentials and build or dependency trees stay on the author's disk.
struct Exclusions(Vec<Regex>);

impl Exclusions {
    fn new() -> Result<Self> {
        let expressions = [
            r"^\.",
            r"^(?:node_modules|dist|coverage)$",
            r"(?i)^(?:credentials?|secrets?)(?:[._-]|$)",
            r"(?i)\.(?:pem|key|p12|pfx|kdbx)$",
            r"^id_(?:rsa|dsa|ecdsa|ed25519)(?:\.|$)",
        ];
        expressions
            .map(pattern)
            .into_iter()
            .collect::<Result<_>>()
            .map(Self)
    }
    fn matches(&self, name: &str) -> bool {
        self.0.iter().any(|expression| expression.is_match(name))
    }
}
