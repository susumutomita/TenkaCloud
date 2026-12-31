//! The generated `problems/` directory that browser builds read.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::digest::source_files;
use crate::io_fault;
use crate::problems::{catalog_metadata, directory_name, problem_directories, read_raw_metadata};
use crate::schema::METADATA_SCHEMA;
use crate::store::CatalogStore;

const MARKER: &str = ".tenkacloud-catalog-view.json";

impl CatalogStore {
    /// Replaces `<root>/problems` with the selected problems, never files it did not generate.
    pub fn materialize(&self, root: &Path) -> Result<()> {
        Ok(self.mutate(|| Ok(self.replace_view(root)?))?)
    }

    fn replace_view(&self, root: &Path) -> Result<()> {
        let staging = tempfile::Builder::new()
            .prefix(".catalog-view-")
            .tempdir_in(root)
            .map_err(io_fault("create a directory in", root))?;
        let mut ids = BTreeSet::new();
        for snapshot in self.selected()? {
            for directory in problem_directories(&snapshot.problem_root)? {
                let id = directory_name(&directory).to_owned();
                let Some(category) = directory.parent().map(directory_name) else {
                    fail!("Invalid problems root");
                };
                let destination = staging.path().join(category).join(&id);
                if !ids.insert(id.clone()) {
                    fail!("Duplicate catalog problem ID: {id}");
                }
                copy_tree(&directory, &destination)?;
                let metadata = Value::Object(catalog_metadata(read_raw_metadata(&directory)?));
                write_json(&destination.join("metadata.json"), &metadata)?;
            }
        }
        let schema: Value = serde_json::from_str(METADATA_SCHEMA)?;
        write_json(&staging.path().join("SCHEMA.json"), &schema)?;
        let marker = staging.path().join(MARKER);
        fs::write(&marker, self.selection_text()?).map_err(io_fault("write", &marker))?;

        let view = root.join("problems");
        if view.join(".git").exists() {
            fail!(
                "Preserve and remove the old submodule checkout before preparing the downloaded catalog"
            );
        }
        if has_entries(&view)? && !view.join(MARKER).exists() {
            fail!(
                "Existing problem files are not a generated catalog view; preserve them before preparing"
            );
        }
        let previous = root.join(".catalog-view-previous");
        if previous.exists() {
            fail!("A previous catalog view swap needs recovery before preparing");
        }
        let had_view = view.exists();
        if had_view {
            fs::rename(&view, &previous).map_err(io_fault("set aside", &view))?;
        }
        if let Err(error) = fs::rename(staging.path(), &view) {
            if had_view {
                fs::rename(&previous, &view).map_err(io_fault("restore", &view))?;
            }
            return Err(io_fault("replace", &view)(error));
        }
        if had_view {
            fs::remove_dir_all(&previous).map_err(io_fault("remove", &previous))?;
        }
        Ok(())
    }
}

fn has_entries(directory: &Path) -> Result<bool> {
    if !directory.exists() {
        return Ok(false);
    }
    let mut entries = fs::read_dir(directory).map_err(io_fault("list", directory))?;
    Ok(entries.next().is_some())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).map_err(io_fault("create", to))?;
    for file in source_files(from)? {
        let target = to.join(&file.relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_fault("create", parent))?;
        }
        fs::copy(&file.path, &target).map_err(io_fault("copy", &file.path))?;
    }
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let text = format!("{}\n", serde_json::to_string_pretty(value)?);
    fs::write(path, text).map_err(io_fault("write", path))
}
