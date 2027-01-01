//! Obtains, verifies, stores and projects problem catalogs.
//!
//! A catalog is acquired once into an immutable, digest-named snapshot. Hosting reads only
//! selected snapshots; events keep the snapshot they were created from.

mod acquire;
mod archive;
mod digest;
pub mod git;
mod https;
mod json;
mod local;
mod pack;
mod permissions;
mod problems;
mod projection;
mod report;
mod schema;
mod source;
mod store;
mod view;

pub use acquire::{AcquisitionError, Imported};
pub use digest::{compute_content_digest, published_digest};
pub use json::{parse as parse_json, stringify as stringify_json};
pub use pack::{
    Finding, Inspection, PLATFORM_VERSION, RUNTIMES, RuntimeTarget, Tested, create_example,
    create_pack, inspect_pack, problem_file, runtime_targets, test_pack, verify_tutorial,
};
pub use permissions::restore_source_permissions;
pub use problems::{
    catalog_metadata, plays_without_a_stack, plugin, problem_directories, read_metadata,
};
pub use projection::{public_catalog_entry, public_metadata, skill_catalog};
pub use report::import_catalog;
pub use schema::{METADATA_SCHEMA, OfferCheck, inspect_catalog};
pub use source::{CatalogLock, GitRevision, LocalRevision, Revision, Selection, Source};
pub use store::{Asset, CatalogStore, Shown, Snapshot};

use std::fmt::Display;
use std::path::Path;

use tenkacloud_core::error::Fault;

fn internal(context: &str, error: impl Display) -> Fault {
    Fault::Internal(format!("{context}: {error}"))
}

fn io_fault(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Fault {
    let path = path.display().to_string();
    move |error| Fault::Internal(format!("Cannot {action} {path}: {error}"))
}
