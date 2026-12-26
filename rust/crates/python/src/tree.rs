//! The files that a function sees. None of them can be changed, and none is a file of this machine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use tenkacloud_core::error::Result;

use crate::archive::entries;

/// By the path without its first `/`; a directory has no content.
#[derive(Default)]
pub(crate) struct Tree(BTreeMap<String, Option<Arc<[u8]>>>);

impl Tree {
    pub fn insert(&mut self, path: &str, content: impl Into<Arc<[u8]>>) {
        for (at, _) in path.match_indices('/') {
            self.0.entry(path[..at].to_owned()).or_default();
        }
        self.0.insert(path.to_owned(), Some(content.into()));
    }
    pub fn directory(&mut self, path: &str) {
        self.0.insert(path.to_owned(), None);
    }
    pub fn unpack(&mut self, directory: &str, archive: &[u8]) -> Result<()> {
        for file in entries(archive)? {
            self.insert(&format!("{directory}/{}", file.name), file.read()?);
        }
        Ok(())
    }
}

pub(crate) enum Node {
    Directory,
    File(Arc<[u8]>),
}

/// The library that all functions share, and one function's own files.
pub(crate) struct Files(pub [Arc<Tree>; 2]);

impl Files {
    pub fn find(&self, path: &str) -> Option<Node> {
        let found = self.0.iter().find_map(|tree| tree.0.get(path));
        match found {
            Some(Some(content)) => Some(Node::File(Arc::clone(content))),
            Some(None) => Some(Node::Directory),
            None => path.is_empty().then_some(Node::Directory),
        }
    }
    /// What is directly in a directory, and whether it is one itself.
    pub fn list(&self, directory: &str) -> Vec<(String, bool)> {
        let prefix = match directory {
            "" => String::new(),
            _ => format!("{directory}/"),
        };
        let mut names = BTreeSet::new();
        for tree in &self.0 {
            for (path, content) in tree.0.range(prefix.clone()..) {
                let Some(name) = path.strip_prefix(&prefix) else {
                    break;
                };
                if !name.contains('/') {
                    names.insert((name.to_owned(), content.is_none()));
                }
            }
        }
        names.into_iter().collect()
    }
}
