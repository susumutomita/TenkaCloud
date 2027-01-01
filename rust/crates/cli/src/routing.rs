//! Select the processes for this run. Only a new event uses the current catalog.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tenkacloud_catalog::{Snapshot, compute_content_digest};
use tenkacloud_cloud::{
    Backend, CloudHosting, Features, StackOffer, stack_directories, stack_offer_where,
};
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{DefinitionKind, EventStatus, HostedEvent, Job, definition_kind};
use tenkacloud_files::has_database_state;
use tenkacloud_sqlite::LocalDatabase;

const VERIFIED: &str = include_str!("../verified-simulators.json");

#[derive(Default)]
pub struct Plan {
    rust: BTreeSet<PathBuf>,
    pub owners: Vec<Backend>,
}

fn assign(verified: &BTreeMap<String, String>, id: &str, digest: &str) -> Backend {
    if verified.get(id).is_some_and(|expected| expected == digest) {
        Backend::Rust
    } else {
        Backend::Go
    }
}

impl Plan {
    pub fn new(data: &Path, editions: &[Snapshot], dual: bool) -> Result<Self> {
        Self::saved(data)?.assign_catalog(editions, dual)
    }

    /// Reread the current problem digests without reopening a running host's database.
    pub fn assign_catalog(self, editions: &[Snapshot], dual: bool) -> Result<Self> {
        let verified: BTreeMap<String, String> = serde_json::from_str(VERIFIED)?;
        let mut plan = self;
        for directory in stack_directories(editions)? {
            let id = directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let owner = if dual && verified.contains_key(id) {
                assign(&verified, id, &compute_content_digest(&directory)?)
            } else {
                Backend::Go
            };
            if owner == Backend::Rust {
                plan.rust.insert(directory);
            }
            plan.require(owner);
        }
        if !dual && plan.owners.contains(&Backend::Rust) {
            fail!(
                "Saved events need the Rust Simulator. Use a build carrying it. No simulator was started."
            );
        }
        // The first connection also handles machine operations (Go only).
        plan.owners.sort_by_key(|owner| *owner == Backend::Rust);
        Ok(plan)
    }

    fn saved(data: &Path) -> Result<Self> {
        let mut plan = Self::default();
        let database = data.join("hosting.sqlite");
        if has_database_state(&database)? {
            let db = LocalDatabase::open_read_only(&database)?;
            let retained = plan.retained(&db);
            db.close()?;
            retained?;
        }
        Ok(plan)
    }

    pub fn check_override(data: &Path) -> Result<()> {
        if Self::saved(data)?.owners.contains(&Backend::Rust) {
            fail!(
                "Saved events need the Rust Simulator in simulator-rust. Restart without --simulator-binary or use a separate --data directory. No simulator was started."
            );
        }
        Ok(())
    }

    fn require(&mut self, owner: Backend) {
        if !self.owners.contains(&owner) {
            self.owners.push(owner);
        }
    }

    fn retained(&mut self, db: &dyn SqlDatabase) -> Result<()> {
        for table in ["host_events", "host_jobs"] {
            let exists =
                format!("SELECT 1 FROM sqlite_master WHERE type='table' AND name='{table}'");
            if db.query(&exists, &[])?.is_empty() {
                continue;
            }
            for row in db.query(&format!("SELECT body FROM {table}"), &[])? {
                let body = text(&row, 0)?;
                if table == "host_events" {
                    let event: HostedEvent = serde_json::from_str(body)?;
                    if event.status != EventStatus::Archived {
                        for problem in event.problems {
                            if definition_kind(&problem.definition)?
                                == DefinitionKind::Cloudformation
                            {
                                self.require(Backend::owner(&problem.definition)?);
                            }
                        }
                    }
                } else {
                    let job: Job = serde_json::from_str(body)?;
                    if job.unit.is_some() && job.kind()? == DefinitionKind::Cloudformation {
                        self.require(Backend::owner(&job.definition)?);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn offer(
        &self,
        editions: &[Snapshot],
        hosting: Option<&CloudHosting>,
    ) -> Result<StackOffer> {
        let mut combined = StackOffer::default();
        for owner in [Backend::Go, Backend::Rust] {
            let none = Features::default();
            let features = hosting
                .and_then(|host| host.bundled_features(owner))
                .unwrap_or(&none);
            let mut offer = stack_offer_where(editions, features, |path| {
                self.rust.contains(path) == (owner == Backend::Rust)
            })?;
            for problem in &mut offer.problems {
                // The host generates this field; it never comes from problem metadata.
                let mut definition: serde_json::Value = serde_json::from_str(&problem.definition)?;
                definition["bundledSimulator"] = owner.name().into();
                problem.definition = definition.to_string().into();
            }
            combined.problems.extend(offer.problems);
            combined.left_out.extend(offer.left_out);
        }
        Ok(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_keeps_both_owners_even_with_no_new_problems() -> Result<()> {
        let directory = tempfile::tempdir().expect("data directory");
        let root = directory.path();
        Plan::check_override(root)?;
        let db = LocalDatabase::open(&root.join("hosting.sqlite"))?;
        db.exec("CREATE TABLE host_jobs(body TEXT)")?;
        for owner in [Backend::Go, Backend::Rust] {
            let mut definition = serde_json::json!({"kind":"cloudformation"});
            if owner == Backend::Rust {
                definition["bundledSimulator"] = "Rust".into();
            }
            let job = serde_json::json!({
                "eventId":"local", "jobId":owner.name(), "problemId":owner.name(),
                "teamId":"team", "definition":definition.to_string(), "unit":"{}",
                "offset":0, "status":"COMPLETE",
            });
            db.query(
                "INSERT INTO host_jobs VALUES (?)",
                tenkacloud_core::params![job.to_string()],
            )?;
            if owner == Backend::Go {
                Plan::check_override(root)?;
            }
        }
        db.close()?;
        let error = Plan::check_override(root).expect_err("single binary cannot open both states");
        assert!(error.to_string().contains("--simulator-binary"));
        let plan = Plan::new(root, &[], true)?;
        assert_eq!(plan.owners, [Backend::Go, Backend::Rust]);
        Ok(())
    }

    #[test]
    fn an_id_and_all_the_bytes_must_match() -> Result<()> {
        let verified: BTreeMap<String, String> = serde_json::from_str(VERIFIED)?;
        assert!(!verified.is_empty());
        for (id, hash) in &verified {
            assert_eq!(hash.len(), 64);
            assert_eq!(assign(&verified, id, hash), Backend::Rust);
            assert_eq!(assign(&verified, id, "changed"), Backend::Go);
            assert_eq!(assign(&verified, "other", hash), Backend::Go);
        }
        Ok(())
    }
}
