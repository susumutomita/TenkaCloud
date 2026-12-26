//! File modes of a snapshot, bound to its digest so a backup that drops them can be repaired.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::digest::{SourceFile, source_files};
use crate::io_fault;
use crate::source::from_json;

const MARKER: &str = ".tenkacloud-source-modes.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Modes {
    schema_version: u8,
    executables: Vec<String>,
}

/// Records which files are executable inside the snapshot, then applies those modes.
pub(crate) fn seal_source_permissions(root: &Path, mut executables: Vec<String>) -> Result<()> {
    let marker = root.join(MARKER);
    if marker.exists() {
        fail!("Catalog uses reserved source permission manifest");
    }
    executables.sort_by(|left, right| crate::json::compare_text(left, right));
    let modes = Modes {
        schema_version: 1,
        executables,
    };
    fs::write(&marker, serde_json::to_vec(&modes)?).map_err(io_fault("write", &marker))?;
    restore_source_permissions(root)
}

/// Applies the sealed modes: 0755 for directories and recorded executables, 0644 otherwise.
pub fn restore_source_permissions(root: &Path) -> Result<()> {
    let files = source_files(root)?;
    let executables: BTreeSet<String> = match files.iter().find(|file| file.relative == MARKER) {
        Some(marker) => {
            let text = fs::read_to_string(&marker.path).map_err(io_fault("read", &marker.path))?;
            let modes: Modes = from_json(&text, "Invalid source permission manifest")?;
            if modes.schema_version != 1 || !modes.executables.iter().all(|path| plain(path)) {
                fail!("Invalid source permission manifest");
            }
            modes.executables.into_iter().collect()
        }
        None => executable_files(&files)?.into_iter().collect(),
    };
    let known: BTreeSet<&str> = files.iter().map(|file| file.relative.as_str()).collect();
    if executables
        .iter()
        .any(|path| !known.contains(path.as_str()))
    {
        fail!("Catalog executable path is missing");
    }
    let mut directories = BTreeSet::from([root.to_owned()]);
    for file in &files {
        let parents = file.path.ancestors().skip(1);
        directories.extend(parents.take_while(|path| *path != root).map(Path::to_owned));
        let mode = if executables.contains(&file.relative) {
            0o755
        } else {
            0o644
        };
        set_mode(&file.path, mode)?;
    }
    directories
        .iter()
        .try_for_each(|path| set_mode(path, 0o755))
}

fn plain(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.split('/').any(|segment| segment == "..")
}

/// Files whose owner may execute them. Windows has no such mode, so none are reported there.
pub(crate) fn executable_files(files: &[SourceFile]) -> Result<Vec<String>> {
    let mut result = Vec::new();
    for file in files {
        if mode(&file.path)? & 0o100 != 0 {
            result.push(file.relative.clone());
        }
    }
    Ok(result)
}

#[cfg(unix)]
fn mode(path: &Path) -> Result<u32> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(path).map_err(io_fault("inspect", path))?;
    Ok(metadata.permissions().mode() & 0o7777)
}

#[cfg(unix)]
fn set_mode(path: &Path, expected: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if mode(path)? == expected {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(expected))
        .map_err(io_fault("set the mode of", path))
}

#[cfg(not(unix))]
fn mode(_: &Path) -> Result<u32> {
    Ok(0)
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> Result<()> {
    Ok(())
}
