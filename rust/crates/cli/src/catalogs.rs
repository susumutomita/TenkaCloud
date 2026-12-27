//! The problems of one run: the catalog this executable was built with, or one that the
//! organizer names.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tenkacloud_catalog::{CatalogStore, Selection, Snapshot, import_catalog, problem_directories};
use tenkacloud_core::error::Result;
use tenkacloud_core::front::Role;

use crate::assets::Catalog;
use crate::http::web::WebFiles;
use crate::output::say;

pub struct Catalogs {
    /// What new events are made of.
    pub editions: Vec<Snapshot>,
    /// These, and the earlier ones, as events may still use them.
    retained: Vec<Snapshot>,
    /// The catalog-store with all of them.
    pub store: PathBuf,
}

impl Catalogs {
    /// `named` is a `catalog-sources.json`, a catalog's own directory, or a catalog-store.
    /// Editions that were selected before stay in the store for the events that use them.
    pub fn select(home: &Path, own: Catalog, named: Option<&Path>) -> Result<Self> {
        let provided = named.filter(|directory| directory.ends_with("catalog-store"));
        let store = CatalogStore::at(&match provided {
            Some(directory) => directory.to_owned(),
            None => home.join("catalog-store"),
        })?;
        let log = &mut |line: &str| say(line);
        match named {
            None if store.is_selected() && store.selects(own.selection)? => {}
            None => {
                import_catalog(|| store.install_archive(own.archive), log)?;
            }
            Some(_) if provided.is_some() => {}
            Some(path) => {
                let selection = if path.is_dir() {
                    Selection::directory(path)?
                } else {
                    Selection::read(path)?
                };
                import_catalog(|| store.download(&selection), log)?;
            }
        }
        let retained = match provided {
            Some(_) => store.provided()?,
            None => store.retained()?,
        };
        let sources = store.selection()?.sources.into_iter();
        let editions = sources.zip(&retained).map(|(revision, kept)| Snapshot {
            revision,
            ..kept.clone()
        });
        let editions = editions.collect();
        Ok(Self {
            editions,
            retained,
            store: store.directory().to_owned(),
        })
    }

    /// The pages of this executable, and what the problems bring along for browsers. Events that use
    /// an earlier edition find its files too.
    pub fn web(&self, pages: &Rc<dyn WebFiles>) -> Result<Rc<dyn WebFiles>> {
        let mut files = BTreeMap::new();
        for edition in &self.retained {
            for problem in problem_directories(&edition.problem_root)? {
                let assets = edition.shown(&problem).assets();
                files.extend(assets.map(|asset| {
                    let page = Role::Participant.application();
                    (format!("{page}{}", asset.address), asset.file)
                }));
            }
        }
        let pages = Rc::clone(pages);
        Ok(Rc::new(WithProblems { pages, files }))
    }
}

struct WithProblems {
    pages: Rc<dyn WebFiles>,
    files: BTreeMap<String, PathBuf>,
}

impl WebFiles for WithProblems {
    fn names(&self) -> Vec<String> {
        let mut names = self.pages.names();
        names.extend(self.files.keys().cloned());
        names
    }
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        match self.files.get(path) {
            Some(file) => std::fs::read(file).ok().map(Cow::Owned),
            None => self.pages.read(path),
        }
    }
    fn packed(&self, path: &str) -> Option<&'static [u8]> {
        self.pages.packed(path)
    }
}
