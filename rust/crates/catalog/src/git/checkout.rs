//! Writing the tree of one verified commit as plain files.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::objects::{Kind, ObjectId, Objects, object_id};
use crate::io_fault;

/// The same subtree may be listed many times, so output is bounded separately from the pack.
const MAX_FILES: usize = 100_000;
const MAX_WRITTEN_BYTES: usize = 1024 * 1024 * 1024;
/// Also bounds how deeply directories can nest.
const MAX_PATH_BYTES: usize = 1024;

/// Writes `subdir` of `commit` into an empty directory and returns its executable files.
///
/// Contents are the exact bytes of the commit: `.gitattributes` conversions are not applied.
pub(super) fn write(
    objects: &Objects,
    commit: &str,
    subdir: &str,
    destination: &Path,
) -> Result<Vec<String>> {
    let mut tree = commit_tree(objects.get(&object_id(commit)?, Kind::Commit)?)?;
    for name in subdir.split('/').filter(|name| !name.is_empty()) {
        let entries = entries(objects.get(&tree, Kind::Tree)?)?;
        tree = match entries.iter().find(|entry| entry.name == name) {
            Some(entry) if entry.mode == Mode::Directory => entry.object,
            Some(entry) if entry.mode == Mode::Link => {
                fail!("Git pack subdirectory is a symbolic link")
            }
            _ => fail!("Pack root '{subdir}' was not found in the fetched repository."),
        };
    }
    let mut writer = Writer {
        objects,
        files: 0,
        bytes: 0,
        executables: Vec::new(),
    };
    writer.directory(&tree, destination, "")?;
    Ok(writer.executables)
}

fn commit_tree(commit: &[u8]) -> Result<ObjectId> {
    let line = commit.split(|byte| *byte == b'\n').next();
    let tree = line
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|line| line.strip_prefix("tree "));
    match tree {
        Some(tree) => object_id(tree),
        None => fail!("The Git commit has no tree"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Directory,
    File,
    Executable,
    Link,
    /// Another repository's commit; its files are not part of this one.
    Submodule,
}

struct TreeEntry<'a> {
    mode: Mode,
    name: &'a str,
    object: ObjectId,
}

fn entries(mut tree: &[u8]) -> Result<Vec<TreeEntry<'_>>> {
    let mut result = Vec::new();
    while !tree.is_empty() {
        let end = tree.iter().position(|byte| *byte == 0);
        let header = end.and_then(|end| std::str::from_utf8(&tree[..end]).ok());
        let Some((end, (mode, name))) = end.zip(header.and_then(|header| header.split_once(' ')))
        else {
            fail!("The Git tree is invalid or has a name that is not UTF-8");
        };
        let Some((object, rest)) = tree[end + 1..].split_first_chunk::<20>() else {
            fail!("The Git tree is invalid");
        };
        let mode = match mode {
            "40000" | "040000" => Mode::Directory,
            "100644" | "100664" => Mode::File,
            "100755" => Mode::Executable,
            "120000" => Mode::Link,
            "160000" => Mode::Submodule,
            mode => fail!("The Git tree has an unsupported file mode {mode}"),
        };
        check_name(name)?;
        result.push(TreeEntry {
            mode,
            name,
            object: *object,
        });
        tree = rest;
    }
    Ok(result)
}

/// A name must stay one path segment on every platform, and never create a repository.
fn check_name(name: &str) -> Result<()> {
    let reserved = matches!(name, "" | "." | "..") || name.eq_ignore_ascii_case(".git");
    if reserved || name.contains(['/', '\\']) {
        fail!("The Git tree has an unsafe file name");
    }
    Ok(())
}

struct Writer<'a> {
    objects: &'a Objects,
    files: usize,
    bytes: usize,
    executables: Vec<String>,
}

impl Writer<'_> {
    fn directory(&mut self, tree: &ObjectId, destination: &Path, prefix: &str) -> Result<()> {
        for entry in entries(self.objects.get(tree, Kind::Tree)?)? {
            let relative = format!("{prefix}{}", entry.name);
            let path = destination.join(entry.name);
            self.files += 1;
            if self.files > MAX_FILES || relative.len() > MAX_PATH_BYTES {
                fail!("The catalog has too many files or too long a path");
            }
            match entry.mode {
                Mode::Link => fail!("Catalog contains a symbolic link: {relative}"),
                Mode::Submodule => fs::create_dir(&path).map_err(io_fault("create", &path))?,
                Mode::Directory => {
                    fs::create_dir(&path).map_err(io_fault("create", &path))?;
                    self.directory(&entry.object, &path, &format!("{relative}/"))?;
                }
                Mode::File | Mode::Executable => {
                    self.file(&entry.object, &path)?;
                    if entry.mode == Mode::Executable {
                        self.executables.push(relative);
                    }
                }
            }
        }
        Ok(())
    }

    fn file(&mut self, object: &ObjectId, path: &Path) -> Result<()> {
        let content = self.objects.get(object, Kind::Blob)?;
        self.bytes += content.len();
        if self.bytes > MAX_WRITTEN_BYTES {
            fail!("The catalog is larger than {MAX_WRITTEN_BYTES} bytes");
        }
        let mut options = OpenOptions::new();
        // Names that a case-insensitive file system merges are refused, not overwritten.
        let file = options.write(true).create_new(true).open(path);
        let written = file.and_then(|mut file| file.write_all(content));
        written.map_err(io_fault("write", path))
    }
}
