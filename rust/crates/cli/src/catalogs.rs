//! The problems of one run: the catalog this executable was built with, or one that the
//! organizer names.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value};
use tenkacloud_catalog::{
    CatalogLock, CatalogStore, Selection, Snapshot, import_catalog, problem_directories,
    public_metadata, read_metadata,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::Problem;

use crate::assets::Catalog;
use crate::output::say;

pub struct Catalogs {
    pub editions: Vec<Snapshot>,
    /// Problems of editions that the web interfaces were not built from, with what these show
    /// of a problem.
    unknown: HashMap<String, Map<String, Value>>,
}

impl Catalogs {
    /// `named` is a `catalog-sources.json`, a catalog's own directory, or a catalog-store.
    /// Editions that were selected before stay in the store for the events that use them.
    pub fn select(home: &Path, own: Catalog, named: Option<&Path>) -> Result<Self> {
        let store = CatalogStore::at(&match named {
            Some(directory) if directory.ends_with("catalog-store") => directory.to_owned(),
            _ => home.join("catalog-store"),
        })?;
        let log = &mut |line: &str| say(line);
        match named {
            None if store.is_selected() && store.selects(own.selection)? => {}
            None => {
                import_catalog(|| store.install_archive(own.archive), log)?;
            }
            Some(directory) if directory.ends_with("catalog-store") => {}
            Some(path) => {
                let selection = if path.is_dir() {
                    Selection::directory(path)?
                } else {
                    Selection::read(path)?
                };
                import_catalog(|| store.download(&selection), log)?;
            }
        }
        Self::of(store.selected()?, own)
    }

    fn of(editions: Vec<Snapshot>, own: Catalog) -> Result<Self> {
        let own = CatalogLock::parse(own.selection)?.sources;
        let own: HashSet<&str> = own.iter().map(|edition| edition.digest()).collect();
        let mut unknown = HashMap::new();
        for edition in &editions {
            if own.contains(edition.revision.digest()) {
                continue;
            }
            for directory in problem_directories(&edition.problem_root)? {
                let shown = public_metadata(&read_metadata(&directory)?, &directory)?;
                if let Some(id) = shown.get("id").and_then(Value::as_str) {
                    unknown.insert(id.to_owned(), shown);
                }
            }
        }
        Ok(Self { editions, unknown })
    }

    /// The same problems with what the interfaces have to be told about them.
    pub fn described(&self, mut problems: Vec<Problem>) -> Vec<Problem> {
        for problem in &mut problems {
            let shown = self.unknown.get(&problem.problem_id);
            problem.organizer_metadata = shown.cloned().map(Value::Object);
        }
        problems
    }

    /// The Battles that can be played here, and why others cannot. The panel of a Battle is code,
    /// and participants' browsers only run what is part of this executable.
    pub fn battles(&self, battles: Vec<Problem>) -> (Vec<Problem>, Vec<String>) {
        let has_own_panel = |battle: &Problem| {
            let shown = self.unknown.get(&battle.problem_id);
            shown.is_some_and(|shown| shown.contains_key("dashboard"))
        };
        let (absent, offered): (Vec<_>, Vec<_>) = battles.into_iter().partition(has_own_panel);
        let reasons = absent.iter().map(|battle| {
            format!(
                "{} is not offered: this edition of it has a panel for participants that is not part of this executable. Use an executable that was built with its catalog.",
                battle.problem_id
            )
        });
        let reasons = reasons.collect();
        (self.described(offered), reasons)
    }
}
