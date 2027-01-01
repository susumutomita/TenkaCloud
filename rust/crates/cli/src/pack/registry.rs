//! Local additions never change an explicit --catalog or the catalog of a cloud build.
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::{NamedTempFile, tempdir};
use tenkacloud_catalog::{CatalogStore, Selection, import_catalog, problem_directories};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::{Unreadable, io_fault, private_directory, read_private};

use crate::assets::{Assets, Catalog};
use crate::catalogs::check_offers;
use crate::output::{say, warn};

const NAME: &str = "added-problems.json";
const LIMIT: u64 = 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    path: PathBuf,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    schema_version: u8,
    sources: Vec<Folder>,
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
                if file.schema_version != 1 || file.sources.iter().any(|s| !s.path.is_absolute()) {
                    fail!("Invalid {NAME}. Expected schemaVersion 1 and absolute paths.");
                }
                Ok(file)
            }
        }
    }

    fn save(&self, home: &Path) -> Result<()> {
        let path = home.join(NAME);
        let error = |e| io_fault(&path, &e);
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() as u64 > LIMIT {
            fail!("{NAME} exceeds the size limit.");
        }
        let mut file = NamedTempFile::new_in(home).map_err(error)?;
        file.write_all(&bytes).map_err(error)?;
        file.as_file().sync_all().map_err(error)?;
        file.persist(&path).map_err(|e| error(e.error))?;
        Ok(())
    }
}

fn standard(store: &CatalogStore, own: Catalog) -> Result<()> {
    if !store.is_selected() || !store.selects(own.selection)? {
        import_catalog(|| store.install_archive(own.archive), &mut |_| {})?;
    }
    Ok(())
}

fn append(store: &CatalogStore, path: &Path) -> Result<Vec<String>> {
    let selection = Selection::directory(path)?;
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
    for directory in problem_directories(&root)? {
        if let Some(id) = directory.file_name() {
            ids.push(id.to_string_lossy().into_owned());
        }
        if directory.join("coordination/plugin.js").is_file()
            || directory.join("portal/panels.js").is_file()
        {
            warn(
                "Local scripts are disabled. They could run on the host or in participants' browsers.",
            );
        }
    }
    Ok(ids)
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
        say("Using --catalog. Registered folders are not included.");
        return Ok(local);
    }
    let store = CatalogStore::at(&home.join("catalog-store"))?;
    standard(&store, own)?;
    for folder in file.sources {
        match append(&store, &folder.path) {
            Ok(ids) => local.personal.extend(ids),
            Err(error) => {
                let message = format!("{}: {error}", folder.path.display());
                warn(&message);
                local.findings.push(message);
            }
        }
    }
    *named = Some(store.directory().to_owned());
    Ok(local)
}

fn refresh(home: &Path) -> Result<()> {
    if crate::command::host_locally(crate::local::reload_catalog(&home.join("host"), None))? {
        say("The running host has the updated catalog.");
    }
    Ok(())
}

pub(super) fn change(args: &[String]) -> Result<()> {
    let home = private_directory(&crate::command::home()?)?;
    let lock = File::open(&home).map_err(|e| io_fault(&home, &e))?;
    lock.try_lock().map_err(|_| {
        Fault::internal(
            "Cannot lock the registration directory. Retry after the other command finishes.",
        )
    })?;
    let mut file = Registry::read(&home)?;
    let candidate = match args {
        [verb] if verb == "list" => None,
        [verb, name] if !name.starts_with('-') && matches!(verb.as_str(), "remove" | "add") => {
            let path = Path::new(name);
            let absolute = std::path::absolute(path).map_err(|e| io_fault(path, &e))?;
            let path = fs::canonicalize(&absolute).unwrap_or(absolute);
            let count = file.sources.len();
            file.sources.retain(|s| s.path != path);
            if verb == "remove" {
                if file.sources.len() == count {
                    fail!("Not registered: {}", path.display());
                }
                file.save(&home)?;
                say(format_args!("Removed {}.", path.display()));
                refresh(&home)?;
                return Ok(());
            }
            Some(path)
        }
        _ => fail!("{}", super::USAGE),
    };

    // Never change a running host's selection while checking a candidate.
    let Some(assets) = Assets::embedded() else {
        fail!("Use a build with the standard catalog.");
    };
    let scratch = tempdir().map_err(|e| io_fault(&home, &e))?;
    let store = CatalogStore::at(&scratch.path().join("catalog-store"))?;
    standard(&store, assets.catalog)?;
    let standard = store.selected()?;
    for (index, snapshot) in standard.iter().enumerate() {
        let count = problem_directories(&snapshot.problem_root)?.len();
        say(format_args!(
            "Source {}: standard {} ({count} problems)",
            index + 1,
            snapshot.revision.commit()
        ));
    }
    let mut index = standard.len() + 1;
    for folder in &file.sources {
        match append(&store, &folder.path) {
            Ok(ids) => {
                say(format_args!(
                    "Source {index}: folder {} ({} problems)",
                    folder.path.display(),
                    ids.len()
                ));
                index += 1;
            }
            Err(error) => {
                warn(format_args!(
                    "Unavailable: {}. {error}",
                    folder.path.display()
                ));
                if candidate.is_some() {
                    fail!("Repair or remove the unavailable folder before adding another.");
                }
            }
        }
    }
    if let Some(path) = candidate {
        say(format_args!("Source {index}: folder {}", path.display()));
        let ids = match append(&store, &path) {
            Ok(ids) => ids,
            Err(error) => {
                let message = format!("{}: {error}", path.display());
                if let Err(report) = crate::command::host_locally(crate::local::reload_catalog(
                    &home.join("host"),
                    Some(message),
                )) {
                    warn(report);
                }
                return Err(error);
            }
        };
        file.sources.push(Folder { path });
        file.save(&home)?;
        say(format_args!("Registered {} problems.", ids.len()));
        for id in ids {
            say(format_args!("  {id}"));
        }
        refresh(&home)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tenkacloud_catalog::create_pack;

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
                Folder {
                    path: home.join("missing"),
                },
                Folder { path: pack.clone() },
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
