//! Local additions never change an explicit --catalog or the catalog of a cloud build.
use std::fs::{self, File};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tempfile::{NamedTempFile, tempdir};
use tenkacloud_catalog::git::GitRequest;
use tenkacloud_catalog::{CatalogStore, Selection, Source, import_catalog, problem_directories};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::error::{refuse, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::sources::{Addition, CatalogSources, Change};
use tenkacloud_files::{Unreadable, io_fault, private_directory, read_private};

use crate::assets::{Assets, Catalog};
use crate::catalogs::check_offers;
use crate::local::CatalogReload;
use crate::output::{say, warn};

const NAME: &str = "added-problems.json";
const LIMIT: u64 = 1024 * 1024;

fn location(source: &Source) -> &str {
    match source {
        Source::Local(local) => &local.path,
        Source::Git(git) => &git.url,
    }
}

fn describe(source: &Source) -> String {
    match source {
        Source::Local(local) => format!("folder {}", local.path),
        Source::Git(git) => format!("Git {} at {}", git.url, git.reference),
    }
}

fn selection(source: &Source) -> Result<Selection> {
    Ok(serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "sources": [source]
    }))?)
}

fn valid(source: &Source) -> bool {
    match source {
        Source::Local(local) => Path::new(&local.path).is_absolute(),
        Source::Git(git) => {
            git.subdir.is_none() && GitRequest::new(&git.url, &git.reference, None).is_ok()
        }
    }
}

fn folder(name: &str) -> Result<Source> {
    if name.contains("://") || name.starts_with('-') {
        fail!("For a public Git repository use an HTTPS URL and --ref <full commit>.");
    }
    let path = Path::new(name);
    let absolute = std::path::absolute(path).map_err(|e| io_fault(path, &e))?;
    let path = fs::canonicalize(&absolute).unwrap_or(absolute);
    Selection::directory(&path)?
        .sources
        .pop()
        .ok_or_else(|| Fault::internal("No directory selected."))
}

fn candidate(args: &[String]) -> Result<(Source, bool)> {
    let (args, allow) = match args {
        [args @ .., flag] if flag == "--allow-code" => (args, true),
        _ => (args, false),
    };
    let source = match args {
        [name] => folder(name)?,
        [url, flag, commit] if flag == "--ref" => {
            let request = GitRequest::new(url, commit, None)?;
            serde_json::from_value(serde_json::json!({
                "url": url, "ref": request.commit
            }))?
        }
        _ => fail!("{}", super::USAGE),
    };
    Ok((source, allow))
}

struct Imported {
    revision: String,
    ids: Vec<String>,
    scripts: bool,
}

fn consent(source: &mut Source, allow: bool, ask: impl FnOnce() -> Result<bool>) -> Result<()> {
    warn(
        "Coordination plugins run on the host and have access to their match engine. Panels can access the whole participant page and session in the browser. Trust covers this source, including future folder changes.",
    );
    let code = allow || ask()?;
    if !code {
        warn("Registering with scripts disabled.");
    }
    match source {
        Source::Local(local) => local.code = code,
        Source::Git(git) => git.code = code,
    }
    Ok(())
}

fn ask_for_code() -> Result<bool> {
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || !std::io::stderr().is_terminal()
        || std::env::var_os("CI").is_some_and(|v| !v.is_empty())
    {
        return Ok(false);
    }
    crate::clear::confirm("Allow the scripts of this source to run? [y/N] ")
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    schema_version: u8,
    sources: Vec<Source>,
}

impl Registry {
    fn read(home: &Path) -> Result<Self> {
        match read_private(&home.join(NAME), LIMIT) {
            Err(Unreadable::Missing) => Ok(Self {
                schema_version: 1,
                sources: Vec::new(),
            }),
            Err(_) => fail!("Cannot read {NAME}. Check the owner, permissions and size."),
            Ok(bytes) => {
                let file: Self = serde_json::from_slice(&bytes).map_err(|_| {
                    Fault::internal(format!("Invalid {NAME}. Check the JSON and source paths."))
                })?;
                if file.schema_version != 1 || file.sources.iter().any(|s| !valid(s)) {
                    fail!(
                        "Invalid {NAME}. Expected schemaVersion 1 and absolute paths or pinned public Git sources."
                    );
                }
                Ok(file)
            }
        }
    }

    fn prepare(&self, home: &Path) -> Result<NamedTempFile> {
        let error = |e| io_fault(&home.join(NAME), &e);
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() as u64 > LIMIT {
            fail!("{NAME} exceeds the size limit.");
        }
        let mut file = NamedTempFile::new_in(home).map_err(error)?;
        file.write_all(&bytes).map_err(error)?;
        file.as_file().sync_all().map_err(error)?;
        Ok(file)
    }

    fn save(&self, home: &Path) -> Result<()> {
        let path = home.join(NAME);
        self.prepare(home)?
            .persist(&path)
            .map_err(|e| io_fault(&path, &e.error))?;
        Ok(())
    }
}

/// Hold the same directory lock from the first read through the host's reply.
/// Prepare the rollback before exposing the candidate, even on a nearly full disk.
struct Registration<'a> {
    home: &'a Path,
    _lock: File,
    previous: Registry,
}

impl<'a> Registration<'a> {
    fn begin(home: &'a Path) -> Result<Self> {
        let lock = File::open(home).map_err(|e| io_fault(home, &e))?;
        lock.try_lock().map_err(|_| {
            Fault::internal(
                "Cannot lock the registration directory. Retry after the other command finishes.",
            )
        })?;
        Ok(Self {
            home,
            _lock: lock,
            previous: Registry::read(home)?,
        })
    }

    fn publish(
        self,
        next: &Registry,
        reload: impl FnOnce() -> Result<CatalogReload>,
    ) -> Result<()> {
        let rollback = self.previous.prepare(self.home)?;
        if Registry::read(self.home)?.sources != self.previous.sources {
            fail!("Registrations changed during validation. Check tenkacloud pack list.");
        }
        next.save(self.home)?;
        match reload() {
            Ok(CatalogReload::Applied) => say("The running host has the updated catalog."),
            Ok(CatalogReload::Inactive) => {}
            Ok(CatalogReload::Rejected(reason)) => {
                if !Registry::read(self.home).is_ok_and(|current| current.sources == next.sources) {
                    fail!(
                        "Host rejected the catalog. Cannot confirm the current registrations, so no rollback was attempted. Check tenkacloud pack list. {reason}"
                    );
                }
                let path = self.home.join(NAME);
                if let Err(error) = rollback.persist(&path) {
                    fail!(
                        "Host rejected the catalog. Could not restore previous registrations. Check tenkacloud pack list. {reason} {}",
                        io_fault(&path, &error.error)
                    );
                }
                fail!("Host rejected the catalog. Previous registrations restored. {reason}");
            }
            Err(error) => fail!(
                "Catalog reload outcome unknown. Check tenkacloud pack list and the running host before retrying. {error}"
            ),
        }
        Ok(())
    }
}

fn standard(store: &CatalogStore, own: Catalog) -> Result<()> {
    if !store.is_selected() || !store.selects(own.selection)? {
        import_catalog(|| store.install_archive(own.archive), &mut |_| {})?;
    }
    Ok(())
}

fn append(store: &CatalogStore, input: &Source) -> Result<Imported> {
    let selection = selection(input)?;
    let mut added = store
        .append_for_host(&selection, check_offers)
        .map_err(|error| Fault::internal(error.for_terminal()))?;
    let Some(source) = added.pop() else {
        fail!("No source imported.");
    };
    let root = store
        .snapshot_directory(source.revision.digest())
        .join(source.revision.problems_root());
    let mut ids = Vec::new();
    let mut scripts = false;
    for directory in problem_directories(&root)? {
        if let Some(id) = directory.file_name() {
            ids.push(id.to_string_lossy().into_owned());
        }
        if directory.join("coordination/plugin.js").is_file()
            || directory.join("portal/panels.js").is_file()
        {
            scripts = true;
        }
    }
    Ok(Imported {
        ids,
        scripts,
        revision: source.revision.commit().to_owned(),
    })
}

fn source_id(source: &Source) -> String {
    tenkacloud_core::js::sha256_hex(location(source))
}

pub(crate) fn include_standard(
    local: &mut tenkacloud_core::domain::LocalCatalog,
    editions: &[tenkacloud_catalog::Snapshot],
) -> Result<()> {
    // Each successful registration appends one edition after the built-in selection.
    let count = local
        .sources
        .iter()
        .filter(|row| row["error"].is_null())
        .count();
    let standard = editions
        .len()
        .checked_sub(count)
        .ok_or_else(|| Fault::internal("Catalog sources do not match the selection."))?;
    for (index, entry) in editions[..standard].iter().enumerate() {
        let ids = problem_directories(&entry.problem_root)?
            .into_iter()
            .filter_map(|p| {
                p.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .collect::<Vec<_>>();
        let place = match &entry.revision {
            tenkacloud_catalog::Revision::Git(g) => g.url.as_str(),
            tenkacloud_catalog::Revision::Local(_) => "bundled",
        };
        local.sources.insert(index,json!({"id":format!("standard-{index}"),"kind":"standard","location":place,"revision":entry.revision.commit(),"problemIds":ids}));
    }
    Ok(())
}

/// A failed registration never becomes part of the baseline. Compare the
/// actual skipped rows, not the last error message shown in the UI.
pub(crate) struct Skipped(Vec<serde_json::Value>);

impl Skipped {
    pub fn from_catalog(catalog: &tenkacloud_core::domain::LocalCatalog) -> Self {
        Self(
            catalog
                .sources
                .iter()
                .filter(|row| row["error"].is_string())
                .cloned()
                .collect(),
        )
    }

    pub fn permits(&self, next: &tenkacloud_core::domain::LocalCatalog) -> bool {
        if next.findings.is_empty() {
            return true;
        }
        let old = &self.0;
        let remaining = Self::from_catalog(next);
        // Only a strict reduction can be a repair. Keep the same location,
        // pinned revision and diagnostic for every remaining unavailable source.
        next.findings.len() < old.len()
            && remaining.0.len() == next.findings.len()
            && remaining.0.iter().all(|row| old.contains(row))
    }
}

/// Skip only the unreadable additions. Never fall back from an explicit catalog.
pub(crate) fn registered(
    home: &Path,
    own: Catalog,
    named: &mut Option<PathBuf>,
) -> Result<tenkacloud_core::domain::LocalCatalog> {
    let mut local = tenkacloud_core::domain::LocalCatalog::default();
    let file = match Registry::read(home) {
        Ok(file) => file,
        Err(error) => {
            warn(&error);
            local.findings.push(error.to_string());
            return Ok(local);
        }
    };
    if file.sources.is_empty() {
        return Ok(local);
    }
    if named.is_some() {
        say("Using --catalog. Registered sources are not included.");
        return Ok(local);
    }
    let store = CatalogStore::at(&home.join("catalog-store"))?;
    standard(&store, own)?;
    for source in file.sources {
        let (kind, revision) = match &source {
            Source::Local(_) => ("folder", None),
            Source::Git(g) => ("git", Some(&g.reference)),
        };
        let mut row = json!({"id":source_id(&source),"kind":kind,"location":location(&source),"revision":revision,"problemIds":[]});
        match append(&store, &source) {
            Ok(imported) => {
                row["problemIds"] = json!(imported.ids);
                row["revision"] = json!(imported.revision);
                local.personal.extend(imported.ids);
            }
            Err(error) => {
                let message = format!("{}: {error}", describe(&source));
                warn(&message);
                local.findings.push(message);
                row["error"] = json!(error.to_string());
            }
        }
        local.sources.push(row);
    }
    *named = Some(store.directory().to_owned());
    Ok(local)
}

enum Action {
    List,
    Remove(String),
    Add(Source, Option<bool>),
}

pub(crate) struct Browser<F> {
    pub home: PathBuf,
    pub catalog: Catalog,
    pub refresh: F,
}

fn browser_action(change: Change<'_>, file: &Registry) -> Result<Action> {
    let find = |id: &str| {
        file.sources.iter().find(|s|source_id(s)==id)
        .ok_or_else(||refuse(422,"Select a registered folder or Git repository. Standard sources cannot be changed."))
    };
    Ok(match change {
        Change::Remove(id) => Action::Remove(location(find(id)?).to_owned()),
        Change::Reload(id, allow) => Action::Add(find(id)?.clone(), allow),
        Change::Add(Addition::Folder { path, allow_code }) => {
            if !Path::new(&path).is_absolute() {
                return Err(refuse(422, "Enter the absolute folder path on this PC."));
            }
            Action::Add(folder(&path)?, allow_code)
        }
        Change::Add(Addition::Git {
            url,
            revision,
            allow_code,
        }) => {
            let (source, _) = candidate(&[url, "--ref".into(), revision])?;
            Action::Add(source, allow_code)
        }
    })
}

impl<F: Fn() -> Result<()>> CatalogSources for Browser<F> {
    fn change(&self, change: Change<'_>) -> Result<()> {
        let registration = Registration::begin(&self.home)?;
        let run = || {
            let action = browser_action(change, &registration.previous)?;
            apply(
                registration,
                self.catalog,
                action,
                || {
                    Ok(match (self.refresh)() {
                        Ok(()) => CatalogReload::Applied,
                        Err(error) => CatalogReload::Rejected(error.to_string()),
                    })
                },
                || {
                    Err(refuse_as(
                        409,
                        "Choose whether to trust this source's plugins and panels.",
                        "code_not_allowed",
                    ))
                },
                |_| {},
            )
        };
        run().map_err(|e| match e {
            Fault::Internal(message) => refuse(422, message),
            other => other,
        })
    }
}

pub(super) fn change(args: &[String]) -> Result<()> {
    let home = private_directory(&crate::command::home()?)?;
    let registration = Registration::begin(&home)?;
    let action = match args {
        [verb] if verb == "list" => Action::List,
        [verb, name] if verb == "remove" && !name.starts_with('-') => {
            Action::Remove(if name.contains("://") {
                name.clone()
            } else {
                location(&folder(name)?).to_owned()
            })
        }
        [verb, rest @ ..] if verb == "add" => {
            let (source, allow) = candidate(rest)?;
            Action::Add(source, allow.then_some(true))
        }
        _ => fail!("{}", super::USAGE),
    };
    apply(
        registration,
        Assets::embedded().map(|assets| assets.catalog),
        action,
        || crate::command::host_locally(crate::local::reload_catalog(&home.join("host"), None)),
        ask_for_code,
        |message| {
            if let Err(report) = crate::command::host_locally(crate::local::reload_catalog(
                &home.join("host"),
                Some(message),
            )) {
                warn(report)
            }
        },
    )
}

fn apply(
    registration: Registration<'_>,
    catalog: impl Into<Option<Catalog>>,
    action: Action,
    refresh: impl FnOnce() -> Result<CatalogReload>,
    ask: impl FnOnce() -> Result<bool>,
    report: impl FnOnce(String),
) -> Result<()> {
    let home = registration.home;
    let mut file = registration.previous.clone();
    let candidate = match action {
        Action::List => None,
        Action::Remove(key) => {
            let count = file.sources.len();
            file.sources.retain(|s| location(s) != key);
            if file.sources.len() == count {
                fail!("Source not registered. Run tenkacloud pack list.");
            }
            registration.publish(&file, refresh)?;
            say(format_args!("Removed {key}."));
            return Ok(());
        }
        Action::Add(source, allow) => {
            file.sources.retain(|s| location(s) != location(&source));
            Some((source, allow))
        }
    };
    // Never change a running host's selection while checking a candidate.
    let Some(own) = catalog.into() else {
        fail!("Use a build with the standard catalog.");
    };
    let scratch = tempdir().map_err(|e| io_fault(home, &e))?;
    let store = CatalogStore::at(&scratch.path().join("catalog-store"))?;
    standard(&store, own)?;
    let standard = store.selected()?;
    for (index, snapshot) in standard.iter().enumerate() {
        let count = problem_directories(&snapshot.problem_root)?.len();
        say(format_args!(
            "Source {}: standard {} ({count} problems)",
            index + 1,
            snapshot.revision.commit()
        ));
    }
    let replacing = candidate.as_ref().is_some_and(|(source, _)| {
        registration
            .previous
            .sources
            .iter()
            .any(|old| location(old) == location(source))
    });
    let mut requires_recovery = false;
    let mut index = standard.len() + 1;
    for source in &file.sources {
        match append(&store, source) {
            Ok(imported) => {
                say(format_args!(
                    "Source {index}: {} ({} problems)",
                    describe(source),
                    imported.ids.len()
                ));
                index += 1;
            }
            Err(error) => {
                warn(format_args!("Unavailable: {}. {error}", describe(source)));
                if candidate.is_some() && !replacing {
                    fail!("Repair or remove the unavailable source before adding another.");
                }
                requires_recovery = true;
            }
        }
    }
    if let Some((mut source, allow)) = candidate {
        say(format_args!("Source {index}: {}", describe(&source)));
        let Imported { ids, scripts, .. } = match append(&store, &source) {
            Ok(ids) => ids,
            Err(error) => {
                let message = format!("{}: {error}", describe(&source));
                report(message);
                return Err(error);
            }
        };
        if scripts {
            consent(&mut source, allow == Some(true), || match allow {
                Some(decision) => Ok(decision),
                None => ask(),
            })?;
        }
        file.sources.push(source);
        registration.publish(&file, || match refresh()? {
            CatalogReload::Inactive if requires_recovery => Ok(CatalogReload::Rejected(
                "Repair or remove the other unavailable sources before registering offline.".into(),
            )),
            outcome => Ok(outcome),
        })?;
        say(format_args!("Registered {} problems.", ids.len()));
        for id in ids {
            say(format_args!("  {id}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tenkacloud_catalog::create_pack;
    #[test]
    fn repair_one_skipped_source_at_a_time_without_accepting_new_failures() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let standard = home.join("standard");
        create_pack(&standard, "docker/compose")?;
        let original = CatalogStore::at(&home.join("origin/catalog-store"))?;
        original.download(&Selection::directory(&standard)?)?;
        let own = Catalog {
            selection: original.selection_text()?.leak(),
            archive: original.build_archive()?.leak(),
        };
        let path = |name: &str| home.join(name).to_string_lossy().into_owned();
        let a = folder(&path("a"))?;
        let b = folder(&path("b"))?;
        let c = folder(&path("c"))?;
        let save = Registry {
            schema_version: 1,
            sources: vec![a.clone(), b.clone(), c.clone()],
        };
        save.save(home)?;
        let read = || registered(home, own, &mut None);
        let startup = read()?;
        assert_eq!(startup.findings.len(), 3);
        let skipped = std::cell::RefCell::new(Skipped::from_catalog(&startup));
        let source = Browser {
            home: home.to_owned(),
            catalog: own,
            refresh: || {
                let next = read()?;
                if !skipped.borrow().permits(&next) {
                    fail!("New or unresolved catalog issue.");
                }
                skipped.replace(Skipped::from_catalog(&next));
                Ok(())
            },
        };
        let remove = |s: &Source| source.change(Change::Remove(&source_id(s)));
        let reload = |s: &Source| source.change(Change::Reload(&source_id(s), None));
        remove(&c)?;
        assert_eq!(read()?.findings.len(), 2);
        assert!(reload(&a).is_err());
        create_pack(&home.join("a"), "aws/cloudformation")?;
        let add = |name: &str| {
            source.change(Change::Add(Addition::Folder {
                path: path(name),
                allow_code: None,
            }))
        };
        assert!(add("another").is_err());
        reload(&a)?;
        let fixed = read()?;
        assert_eq!(fixed.findings.len(), 1);
        assert!(fixed.personal.contains("first-secret"));
        let previous = Registry::read(home)?.sources;
        // A newly broken sibling must still roll back removal, even if another
        // source was previously skipped and the total count stays the same.
        let metadata = home.join("a/problems/challenges/first-secret/metadata.json");
        let content = fs::read(&metadata).map_err(|e| io_fault(&metadata, &e))?;
        fs::write(&metadata, "{}").map_err(|e| io_fault(&metadata, &e))?;
        assert!(remove(&b).is_err());
        assert_eq!(Registry::read(home)?.sources, previous);
        fs::write(&metadata, content).map_err(|e| io_fault(&metadata, &e))?;
        create_pack(&home.join("b"), "aws/cloudformation")?;
        assert!(reload(&b).is_err(), "duplicate must be refused");
        assert_eq!(Registry::read(home)?.sources, previous);
        remove(&b)?;
        assert!(read()?.findings.is_empty());
        assert_eq!(Registry::read(home)?.sources, vec![a]);
        Ok(())
    }
    #[test]
    fn browser_registration_waits_for_consent_and_preserves_files() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let standard = home.join("standard");
        create_pack(&standard, "docker/compose")?;
        let original = CatalogStore::at(&home.join("origin/catalog-store"))?;
        original.download(&Selection::directory(&standard)?)?;
        let own = Catalog {
            selection: original.selection_text()?.leak(),
            archive: original.build_archive()?.leak(),
        };
        let pack = home.join("own");
        create_pack(&pack, "aws/cloudformation")?;
        let panel = pack.join("problems/challenges/first-secret/portal/panels.js");
        fs::create_dir_all(panel.parent().expect("parent")).map_err(|e| io_fault(&panel, &e))?;
        fs::write(&panel, "// synthetic panel").map_err(|e| io_fault(&panel, &e))?;
        let source = Browser {
            home: home.to_owned(),
            catalog: own,
            refresh: || Ok(()),
        };
        let add = |allow_code| {
            source.change(Change::Add(Addition::Folder {
                path: pack.to_string_lossy().into_owned(),
                allow_code,
            }))
        };
        let error = add(None).expect_err("code choice");
        assert_eq!((error.status(), error.kind()), (409, "code_not_allowed"));
        assert!(Registry::read(home)?.sources.is_empty());
        add(Some(false))?;
        let saved = Registry::read(home)?;
        assert_eq!(saved.sources.len(), 1);
        assert!(matches!(&saved.sources[0],Source::Local(local) if !local.code));
        let id = source_id(&saved.sources[0]);
        assert_eq!(
            source
                .change(Change::Remove("standard-0"))
                .expect_err("standard")
                .status(),
            422
        );
        assert_eq!(
            source
                .change(Change::Reload(&id, None))
                .expect_err("confirm again")
                .status(),
            409
        );
        assert_eq!(Registry::read(home)?.sources, saved.sources);
        source.change(Change::Reload(&id, Some(false)))?;
        source.change(Change::Remove(&id))?;
        assert!(Registry::read(home)?.sources.is_empty());
        assert!(panel.exists());
        Ok(())
    }

    #[test]
    fn rejected_reregistration_restores_the_whole_registry_for_the_next_start() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let standard = home.join("standard");
        create_pack(&standard, "docker/compose")?;
        let original = CatalogStore::at(&home.join("origin/catalog-store"))?;
        original.download(&Selection::directory(&standard)?)?;
        let own = Catalog {
            selection: original.selection_text()?.leak(),
            archive: original.build_archive()?.leak(),
        };
        let pack = home.join("pack");
        create_pack(&pack, "aws/cloudformation")?;
        let previous = Registry {
            schema_version: 1,
            sources: vec![folder(&pack.to_string_lossy())?],
        };
        previous.save(home)?;
        let mut next = previous.clone();
        consent(&mut next.sources[0], true, || panic!("explicit permission"))?;
        next.sources
            .push(folder(&home.join("new").to_string_lossy())?);
        let rejected = Registration::begin(home)?
            .publish(&next, || {
                assert_eq!(Registry::read(home)?.sources, next.sources);
                assert!(Registration::begin(home).is_err());
                Ok(CatalogReload::Rejected("--gateway-ports overlap".into()))
            })
            .expect_err("gateway conflict");
        assert!(rejected.to_string().contains("--gateway-ports overlap"));
        assert_eq!(Registry::read(home)?.sources, previous.sources);
        let restarted = registered(home, own, &mut None)?;
        assert!(restarted.findings.is_empty());
        assert!(restarted.personal.contains("first-secret"));
        let selected = CatalogStore::at(&home.join("catalog-store"))?.selected()?;
        assert_eq!(selected.len(), 2);
        assert!(!selected[1].revision.code());
        let removal = Registry {
            schema_version: 1,
            sources: Vec::new(),
        };
        Registration::begin(home)?
            .publish(&removal, || Ok(CatalogReload::Rejected("declined".into())))
            .expect_err("rejected removal");
        assert_eq!(Registry::read(home)?.sources, previous.sources);
        Ok(())
    }

    #[test]
    fn lost_reply_or_concurrent_change_never_rolls_back_blindly() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let candidate = Registry {
            schema_version: 1,
            sources: vec![folder(&home.join("one").to_string_lossy())?],
        };
        let error = Registration::begin(home)?
            .publish(&candidate, || Err(Fault::internal("lost reply")))
            .expect_err("unknown outcome");
        assert!(error.to_string().contains("outcome unknown"));
        assert_eq!(Registry::read(home)?.sources, candidate.sources);
        let newer = Registry {
            schema_version: 1,
            sources: vec![folder(&home.join("two").to_string_lossy())?],
        };
        let removal = Registry {
            schema_version: 1,
            sources: Vec::new(),
        };
        let error = Registration::begin(home)?
            .publish(&removal, || {
                newer.save(home)?;
                Ok(CatalogReload::Rejected("declined".into()))
            })
            .expect_err("changed during reload");
        assert!(error.to_string().contains("no rollback"));
        assert_eq!(Registry::read(home)?.sources, newer.sources);
        Ok(())
    }

    #[test]
    fn public_git_is_pinned_and_panels_require_consent() -> Result<()> {
        use tenkacloud_catalog::git::GitRemote;
        const URL: &str = "https://example.invalid/pack.git";
        const COMMIT: &str = "1234567890123456789012345678901234567890";
        struct Synthetic;
        impl GitRemote for Synthetic {
            fn resolve(&self, url: &str, reference: &str) -> Result<String> {
                assert_eq!((url, reference), (URL, COMMIT));
                Ok(reference.to_owned())
            }
            fn fetch(&self, request: &GitRequest, destination: &Path) -> Result<Vec<String>> {
                assert_eq!(request.commit, COMMIT);
                create_pack(destination, "aws/cloudformation")?;
                let panel = destination.join("problems/challenges/first-secret/portal/panels.js");
                fs::create_dir_all(panel.parent().expect("portal"))
                    .map_err(|e| io_fault(&panel, &e))?;
                fs::write(&panel, "// synthetic panel").map_err(|e| io_fault(&panel, &e))?;
                Ok(Vec::new())
            }
        }
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let store = CatalogStore::below(home)?;
        assert!(candidate(&[URL.into(), "--ref".into(), "main".into()]).is_err());
        assert!(candidate(&[URL.into()]).is_err());
        let mut args = vec![URL.into(), "--ref".into(), COMMIT.into()];
        for (flag, answer) in [(false, false), (false, true), (true, false)] {
            if flag {
                args.push("--allow-code".into());
            }
            let (mut source, allow) = candidate(&args)?;
            assert_eq!(allow, flag);
            consent(&mut source, allow, || {
                assert!(!flag);
                Ok(answer)
            })?;
            let registry = Registry {
                schema_version: 1,
                sources: vec![source],
            };
            registry.save(home)?;
            let saved = Registry::read(home)?;
            assert_eq!(saved.sources, registry.sources);
            let choice = selection(&saved.sources[0])?;
            store.download_with(&choice, &Synthetic)?;
            let selected = store.selected()?;
            let snapshot = &selected[0];
            assert_eq!(snapshot.revision.commit(), COMMIT);
            let problem = problem_directories(&snapshot.problem_root)?;
            assert_eq!(snapshot.shown(&problem[0]).panels.is_some(), flag || answer);
        }
        Ok(())
    }

    #[test]
    fn local_code_permission_is_not_inherited_on_a_new_add() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let name = tmp.path().join("my-pack").to_string_lossy().into_owned();
        let (mut source, allow) = candidate(&[name.clone(), "--allow-code".into()])?;
        consent(&mut source, allow, || panic!("explicit permission"))?;
        assert_eq!(serde_json::to_value(&source)?["code"], true);
        let (fresh, allow) = candidate(&[name])?;
        assert!(!allow);
        assert_eq!(location(&source), location(&fresh));
        assert!(serde_json::to_value(&fresh)?.get("code").is_none());
        Ok(())
    }

    #[test]
    fn folders_are_private_reloaded_and_skipped_individually() -> Result<()> {
        let tmp = tempdir().map_err(|e| Fault::internal(e.to_string()))?;
        let home = tmp.path();
        let source = home.join("source");
        create_pack(&source, "docker/compose")?;
        let original = CatalogStore::at(&home.join("origin/catalog-store"))?;
        original.download(&Selection::directory(&source)?)?;
        let own = Catalog {
            selection: original.selection_text()?.leak(),
            archive: original.build_archive()?.leak(),
        };
        let mut named = None;
        registered(home, own, &mut named)?;
        assert!(named.is_none());
        let pack = home.join("pack");
        create_pack(&pack, "aws/cloudformation")?;
        let registry = Registry {
            schema_version: 1,
            sources: vec![
                folder(&home.join("missing").to_string_lossy())?,
                folder(&pack.to_string_lossy())?,
            ],
        };
        registry.save(home)?;
        let path = home.join(NAME);
        let mode = fs::metadata(&path)
            .map_err(|e| io_fault(&path, &e))?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let mut explicit = Some(source.clone());
        registered(home, own, &mut explicit)?;
        assert_eq!(explicit, Some(source));
        let info = registered(home, own, &mut named)?;
        assert!(info.personal.contains("first-secret"));
        assert_eq!(info.findings.len(), 1);
        let store = CatalogStore::at(&home.join("catalog-store"))?;
        assert_eq!(named.as_deref(), Some(store.directory()));
        let selected = store.selected()?;
        assert_eq!(selected.len(), 2);
        let old = selected[1].revision.clone();
        let file = pack.join("problems/challenges/first-secret/metadata.json");
        let error = |e| io_fault(&file, &e);
        let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&file).map_err(error)?)?;
        data["title"] = "Revised exercise".into();
        fs::write(&file, serde_json::to_vec(&data)?).map_err(error)?;
        registered(home, own, &mut None)?;
        assert_ne!(store.selected()?[1].revision, old);
        assert!(store.retained()?.iter().any(|e| e.revision == old));
        fs::write(&file, "{}").map_err(error)?;
        registered(home, own, &mut None)?;
        assert_eq!(store.selected()?.len(), 1);
        assert!(store.retained()?.iter().any(|e| e.revision == old));
        Ok(())
    }
}
