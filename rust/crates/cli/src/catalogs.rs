//! The problems of one run: the catalog this executable was built with, or one that the
//! organizer names.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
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
                // Nobody asked for an import here, so only its failure is told.
                import_catalog(|| store.install_archive(own.archive), &mut |_| {})?;
            }
            Some(_) if provided.is_some() => {}
            Some(path) => {
                let selection = if path.is_dir() {
                    Selection::directory(path)?
                } else {
                    Selection::read(path)?
                };
                import_catalog(|| store.download_for_host(&selection, startup_offers), log)?;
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

    /// Of every edition whose files [`Catalogs::web`] has.
    pub fn digests(&self) -> Vec<String> {
        let editions = self.retained.iter();
        let digests = editions.map(|edition| edition.revision.digest().to_owned());
        digests.collect()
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

/// Validate definitions offline. Never forward parser output, template data or tool stderr.
pub(crate) fn check_offers(
    snapshot: &Snapshot,
    candidates: &HashSet<PathBuf>,
) -> Result<Vec<tenkacloud_catalog::Finding>> {
    inspect_offers(snapshot, candidates, true)
}

/// Docker definition failures go into the local host's unavailable list. The CLI validator
/// instead returns them alongside the other findings, without needing a Docker daemon.
fn startup_offers(
    snapshot: &Snapshot,
    candidates: &HashSet<PathBuf>,
) -> Result<Vec<tenkacloud_catalog::Finding>> {
    inspect_offers(snapshot, candidates, false)
}

fn inspect_offers(
    snapshot: &Snapshot,
    candidates: &HashSet<PathBuf>,
    validating: bool,
) -> Result<Vec<tenkacloud_catalog::Finding>> {
    use tenkacloud_catalog::Finding;
    use tenkacloud_cloud::{Features, stack_offer_where};
    let sources = std::slice::from_ref(snapshot);
    let features = Features {
        amazon: true,
        other_clouds: true,
        ..Features::default()
    };
    let include = |path: &Path| candidates.contains(path);
    let cloud = stack_offer_where(sources, &features, include)?;
    let (docker, rejected) = tenkacloud_docker::docker_offer_where(sources, include)?;
    let (battles, others) = tenkacloud_battle::coordination_catalog_where(sources, include)?;
    let mut omitted = cloud.left_out;
    omitted.extend(others);
    let offered = cloud.problems.iter().chain(&docker).chain(&battles);
    let ids: std::collections::HashSet<_> = offered
        .map(|p| p.problem_id.as_str())
        .chain(rejected.iter().map(|issue| issue.problem_id.as_str()))
        .collect();
    let mut findings = Vec::new();
    for directory in candidates {
        let id = directory.file_name().unwrap_or_default().to_string_lossy();
        if ids.contains(id.as_ref()) {
            continue;
        }

        let reason = omitted
            .iter()
            .find(|p| p.problem_id == id)
            .map_or("", |p| p.reason.as_str());
        let (path, message) =
            if reason.starts_with("its Azure template is written in Bicep, and there is no ") {
                continue;
            } else if reason.starts_with("its catalog may not run code here") {
                // Execution permission belongs to the host. Validation never grants it.
                if directory.join("coordination/plugin.js").is_file() {
                    continue;
                }
                (
                    "interTeamCoordination.plugin",
                    "build coordination/plugin.js for the battle",
                )
            } else if reason == "it declares no scoring" {
                (
                    "scoring",
                    "declare a supported scoring kind and its required fields",
                )
            } else if reason.starts_with("scoring") || reason.starts_with("its scoring") {
                (
                    "scoring",
                    "check scoring kind, points, outputs and hints against the runtime",
                )
            } else if reason.is_empty() {
                (
                    "runtime",
                    "choose a supported runtime and matching scoring kind",
                )
            } else {
                (
                    "runtime.entry",
                    "check the deployment template, required parameters and runtime settings",
                )
            };
        let file = directory
            .strip_prefix(&snapshot.directory)
            .map_err(|_| tenkacloud_core::error::Fault::internal("Invalid catalog path"))?;
        findings.push(Finding {
            file: file.join("metadata.json").display().to_string(),
            code: "PROBLEM_NOT_OFFERED",
            path: path.into(),
            message: message.into(),
        });
    }
    if validating {
        findings.extend(rejected.into_iter().map(|issue| issue.finding));
    }
    Ok(findings)
}

/// A catalog change also replaces the index of browser files. The replacement
/// includes all retained snapshots, so ongoing events keep their assets.
pub(crate) struct LiveFiles(pub std::cell::RefCell<Rc<dyn WebFiles>>);
impl WebFiles for LiveFiles {
    fn names(&self) -> Vec<String> {
        self.0.borrow().names()
    }
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        self.0.borrow().read(path)
    }
    fn packed(&self, path: &str) -> Option<&'static [u8]> {
        self.0.borrow().packed(path)
    }
}
