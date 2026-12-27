//! Selects the sample problems, so that CI builds without the network.

use std::path::Path;

use tenkacloud_catalog::{CatalogStore, Revision, Selection};

use crate::Built;

/// Never replaces problems that a person selected.
pub fn select(root: &Path, store: &CatalogStore) -> Built<()> {
    if std::env::var_os("CI").is_none_or(|value| value != "true") {
        return Err("The sample problems are selected on machines of CI only.".into());
    }
    let fixtures = root.join("rust/fixtures");
    if store.is_selected() {
        let editions = store.selection()?.all();
        let own = editions.iter().all(|edition| match edition {
            Revision::Local(edition) => Path::new(&edition.path).starts_with(&fixtures),
            Revision::Git(_) => false,
        });
        if !own {
            return Err("Other problems are selected already.".into());
        }
    }
    store.download(&Selection::read(&fixtures.join("samples.json"))?)?;
    Ok(store.materialize(root)?)
}
