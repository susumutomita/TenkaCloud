//! The key that ties competitor roles to one installation, kept in its private directory.

use std::path::Path;

use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::{DefinitionKind, Job, definition_kind};
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{has_database_state, lstat, persistent_key, private_directory};
use tenkacloud_sqlite::LocalDatabase;

/// No marker records that a Simulator was ever connected; only retained AWS records prove it.
fn has_aws_state(database: &dyn SqlDatabase) -> Result<bool> {
    let table = |name: &str| {
        let sql = format!("SELECT 1 FROM sqlite_master WHERE type='table' AND name='{name}'");
        Ok::<_, Fault>(!database.query(&sql, &[])?.is_empty())
    };
    let account = "SELECT 1 FROM host_accounts LIMIT 1";
    if table("host_accounts")? && !database.query(account, &[])?.is_empty() {
        return Ok(true);
    }
    if !table("host_jobs")? {
        return Ok(false);
    }
    for row in database.query("SELECT body FROM host_jobs", &[])? {
        let job: Job = serde_json::from_str(text(&row, 0)?)?;
        if definition_kind(&job.definition)? == DefinitionKind::Cloudformation {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The ExternalId every competitor role of this installation requires. Existing AWS records whose
/// key is missing mean a partial restore, which a new key would only hide.
pub fn external_id(directory: &Path, platform: &dyn Platform) -> Result<String> {
    let directory = private_directory(directory)?;
    let database = directory.join("hosting.sqlite");
    let existing = has_database_state(&database)?;
    if existing {
        persistent_key(&directory.join("host-key"), platform, false)?;
    }
    let path = directory.join("competitor-external-id");
    let mut allow_create = !existing;
    if existing && lstat(&path)?.is_none() {
        let database = LocalDatabase::open_read_only(&database)?;
        let retained = has_aws_state(&database);
        database.close()?;
        allow_create = !retained?;
    }
    persistent_key(&path, platform, allow_create)
}
