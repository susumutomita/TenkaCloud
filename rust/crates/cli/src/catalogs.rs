//! The problems of one run: the catalog this executable was built with, or one that the
//! organizer names.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;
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
    /// Problems with a panel for participants that this executable was built without.
    without_panel: HashSet<String>,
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
        let mut without_panel = HashSet::new();
        for edition in &editions {
            if own.contains(edition.revision.digest()) {
                continue;
            }
            for directory in problem_directories(&edition.problem_root)? {
                let shown = public_metadata(&read_metadata(&directory)?, &directory)?;
                let id = shown.get("id").and_then(Value::as_str);
                if let Some(id) = id.filter(|_| shown.contains_key("dashboard")) {
                    without_panel.insert(id.to_owned());
                }
            }
        }
        Ok(Self {
            editions,
            without_panel,
        })
    }

    /// The Battles that can be played here, and why others cannot. The panel of a Battle is code,
    /// and participants' browsers only run what is part of this executable.
    pub fn battles(&self, battles: Vec<Problem>) -> (Vec<Problem>, Vec<String>) {
        let is_absent = |battle: &Problem| self.without_panel.contains(&battle.problem_id);
        let (absent, offered): (Vec<_>, Vec<_>) = battles.into_iter().partition(is_absent);
        let reasons = absent.iter().map(|battle| {
            format!(
                "{} is not offered: this edition of it has a panel for participants that is not part of this executable. Use an executable that was built with its catalog.",
                battle.problem_id
            )
        });
        (offered, reasons.collect())
    }
}
