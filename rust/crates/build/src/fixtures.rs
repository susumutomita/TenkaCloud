//! Selects the problems of the tests, so that CI builds without the network.

use std::fs;
use std::path::Path;

use tenkacloud_catalog::{CatalogStore, Revision, Selection, problem_directories};

use crate::Built;

/// Never replaces problems that a person selected.
pub fn select(root: &Path, store: &CatalogStore) -> Built<()> {
    if std::env::var_os("CI").is_none_or(|value| value != "true") {
        return Err("The problems of the tests are selected on machines of CI only.".into());
    }
    let inputs = root.join(".tenkacloud/ci-catalog-inputs");
    if store.is_selected() {
        let editions = store.selection()?.all();
        let own = editions.iter().all(|edition| match edition {
            Revision::Local(edition) => Path::new(&edition.path).starts_with(&inputs),
            Revision::Git(_) => false,
        });
        if !own {
            return Err("Other problems are selected already.".into());
        }
    }
    if inputs.exists() {
        fs::remove_dir_all(&inputs)?;
    }
    let (current, retained) = (inputs.join("current"), inputs.join("retained"));
    let fixtures = root.join("rust/fixtures/ci-catalog");
    unpack(&fixtures.join("current"), &current)?;
    // An event may still use this edition. It has another name and the same files otherwise.
    unpack(
        &fixtures.join("current/battles/crypto-battle"),
        &retained.join("battles/ac26-crypto-battle"),
    )?;
    unpack(&fixtures.join("retained"), &retained)?;
    for edition in [&retained, &current] {
        describe(edition)?;
        store.download(&Selection::directory(edition)?)?;
    }
    Ok(store.materialize(root)?)
}

/// The files have another ending in the repository, so that no tool takes them for its own.
fn unpack(source: &Path, destination: &Path) -> Built<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().ok_or("A file has no UTF-8 name.")?;
        if entry.file_type()?.is_dir() {
            unpack(&entry.path(), &destination.join(name))?;
        } else if let Some(name) = name.strip_suffix(".fixture") {
            fs::copy(entry.path(), destination.join(name))?;
        }
    }
    Ok(())
}

fn describe(catalog: &Path) -> Built<()> {
    for problem in problem_directories(catalog)? {
        let id = problem.file_name().unwrap_or_default().to_string_lossy();
        for name in ["README.md", "README.ja.md"] {
            fs::write(
                problem.join(name),
                format!("# {id}\n\nPlatform test fixture.\n"),
            )?;
        }
    }
    Ok(())
}
