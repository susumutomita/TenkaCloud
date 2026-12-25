//! The canonical identity of a snapshot: every path and every byte below its root.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};

use crate::json::compare_text;
use crate::{internal, io_fault};

/// A regular file and its slash-separated path below the root.
pub(crate) struct SourceFile {
    pub relative: String,
    pub path: PathBuf,
}

/// Hex SHA-256 over every file in path order, each contributing its length-prefixed path and
/// length-prefixed bytes. Links and special files are refused, so nothing escapes the digest.
pub fn compute_content_digest(root: &Path) -> Result<String> {
    digest(source_files(root)?)
}

/// The same over what an author publishes of a pack: hidden files, links, `node_modules` and
/// `dist` are left out.
pub fn published_digest(root: &Path) -> Result<String> {
    digest(files(root, true)?)
}

fn digest(files: Vec<SourceFile>) -> Result<String> {
    let mut hash = Sha256::new();
    for file in files {
        let content = fs::read(&file.path).map_err(io_fault("read", &file.path))?;
        hash.update(format!("{}:", file.relative.len()));
        hash.update(&file.relative);
        hash.update(format!("{}:", content.len()));
        hash.update(content);
    }
    Ok(js::hex(&hash.finalize()))
}

/// Every file below an unlinked directory, in digest order.
pub(crate) fn source_files(root: &Path) -> Result<Vec<SourceFile>> {
    files(root, false)
}

fn files(root: &Path, published: bool) -> Result<Vec<SourceFile>> {
    let metadata = fs::symlink_metadata(root).map_err(io_fault("inspect", root))?;
    if !metadata.is_dir() {
        fail!("Catalog root must be an unlinked directory");
    }
    let mut files = Vec::new();
    let mut pending = vec![(root.to_owned(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(io_fault("list", &directory))? {
            let entry = entry.map_err(io_fault("list", &directory))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(io_fault("inspect", &path))?;
            let Ok(name) = entry.file_name().into_string() else {
                fail!("Catalog file name is not UTF-8: {}", path.display());
            };
            let built = ["node_modules", "dist"].contains(&name.as_str());
            if published && (built || name.starts_with('.') || kind.is_symlink()) {
                continue;
            }
            if kind.is_symlink() {
                fail!("Catalog contains a symbolic link: {name}");
            }
            let relative = format!("{prefix}{name}");
            if kind.is_dir() {
                pending.push((path, format!("{relative}/")));
            } else if kind.is_file() {
                files.push(SourceFile { relative, path });
            } else {
                fail!("Unsupported catalog file: {}", path.display());
            }
        }
    }
    files.sort_by(|left, right| compare_text(&left.relative, &right.relative));
    Ok(files)
}

/// Reads JSON the way the browser build does: key order and numbers as JavaScript has them.
pub(crate) fn read_json(path: &Path) -> Result<serde_json::Value> {
    let text = fs::read_to_string(path).map_err(io_fault("read", path))?;
    crate::json::parse(&text)
        .map_err(|error| internal(&format!("Invalid JSON: {}", path.display()), error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_equals_the_typescript_encoding() {
        // Expected value printed by `computeContentDigest(root, true)` for the same tree.
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("a/.hidden")).unwrap();
        fs::create_dir_all(root.path().join("empty")).unwrap();
        fs::write(root.path().join("a/.hidden/x"), b"\x00\xff").unwrap();
        fs::write(root.path().join("a-b"), b"dash").unwrap();
        fs::write(root.path().join("a/b"), b"").unwrap();
        fs::write(root.path().join("\u{fb01}"), b"bmp").unwrap();
        fs::write(root.path().join("\u{1f600}"), b"astral").unwrap();
        assert_eq!(
            compute_content_digest(root.path()).unwrap(),
            "3f4e81bd19cc4eb4aa9cb5e77576ed812a09b916c5cd3aace3251a079d736163"
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused_rather_than_skipped() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("file"), b"x").unwrap();
        std::os::unix::fs::symlink("file", root.path().join("link")).unwrap();
        let error = compute_content_digest(root.path()).unwrap_err().to_string();
        assert!(error.contains("symbolic link"), "{error}");
        let linked = root.path().join("linked-root");
        std::os::unix::fs::symlink(root.path(), &linked).unwrap();
        assert!(compute_content_digest(&linked).is_err());
    }
}
