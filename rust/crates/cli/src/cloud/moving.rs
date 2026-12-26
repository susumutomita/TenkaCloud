//! An organization as a file, back from it, and out of the database.

use std::io::Write;
use std::path::Path;

use tenkacloud_core::environments::Unfinished;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{create_new, io_fault};
use tenkacloud_replica::{
    Archive, State, delete_organization, note, owner, reopen, restore, state,
};
use tenkacloud_worker::Organization;

use super::Database;
use crate::output::say;
use crate::platform::LocalPlatform;

fn left(unfinished: &Unfinished) -> String {
    format!(
        "{} running event(s) and {} environment(s)",
        unfinished.events.len(),
        unfinished.environments
    )
}

impl Database {
    async fn state(&self, name: &str) -> Result<State> {
        match state(&*self.remote, name).await? {
            Some(state) => Ok(state),
            None => fail!("There is no organization {name}."),
        }
    }
    async fn mark(&self) -> Result<String> {
        match owner(&*self.remote).await? {
            Some(mark) => Ok(mark),
            None => fail!(
                "This database belongs to no service yet. Deploy the service with this database first."
            ),
        }
    }
    async fn close(&self, organization: &Organization, name: &str) -> Result<()> {
        if !organization.close().await? {
            fail!("The service is still working on {name}. It stays open; try again.");
        }
        note(&*self.remote, name, "closed").await
    }

    pub(super) async fn export(&self, name: &str, output: &Path, close: bool) -> Result<()> {
        let state = self.state(name).await?;
        if state == State::Incomplete {
            fail!("Restoring or deleting {name} did not end. Repeat that first.");
        }
        let mark = self.mark().await?;
        let organization = self.organization(name, None).await?;
        let refused = |error| io_fault(output, &error);
        // Before anything changes: what cannot be written must not close the organization.
        let mut file = create_new(output).map_err(refused)?;
        let archive = async {
            if close && state == State::Open {
                self.close(&organization, name).await?;
            }
            let archive = organization.export(&mark).await?;
            let text = archive.to_text()?;
            file.write_all(text.as_bytes()).map_err(refused)?;
            file.sync_all().map_err(refused)?;
            Ok(archive)
        };
        let archive = match archive.await {
            Ok(archive) => archive,
            Err(fault) => {
                std::fs::remove_file(output).map_err(refused)?;
                return Err(fault);
            }
        };
        note(&*self.remote, name, "exported").await?;
        say(format_args!(
            "Exported {} rows of {name} to {}.",
            archive.len(),
            output.display()
        ));
        if archive.closed() {
            say(format_args!(
                "Nobody can use {name} here until: tenkacloud cloud reopen --organization {name}"
            ));
        }
        Ok(())
    }

    pub(super) async fn restore(&self, input: &Path, take_over: bool) -> Result<()> {
        let text = std::fs::read_to_string(input).map_err(|error| io_fault(input, &error))?;
        let archive = Archive::parse(&text)?;
        let name = archive.organization();
        if archive.service() != self.mark().await? {
            fail!(
                "{name} was exported from a service with another key, which sealed the keys in it. Restore it into a database of that service."
            );
        }
        let organization = self.organization(name, None).await?;
        organization.load(&archive)?;
        let unfinished = organization.host().unfinished()?;
        if !archive.closed() && !unfinished.is_empty() && !take_over {
            fail!(
                "{name} was still served when it was exported, with {}. If that service still exists, both would work on them. Export it there with --close, or say --take-over if nothing serves it any more.",
                left(&unfinished)
            );
        }
        let attempt = LocalPlatform.now().to_string() + &std::process::id().to_string();
        restore(&*self.remote, &archive, &attempt).await?;
        say(format_args!(
            "Restored {} rows of {name}. It is served from now on. Whoever organizes it, and members of teams, sign in again.",
            archive.len()
        ));
        Ok(())
    }

    pub(super) async fn reopen(&self, name: &str) -> Result<()> {
        if !reopen(&*self.remote, name).await? {
            fail!("{name} is not closed.");
        }
        note(&*self.remote, name, "reopened").await?;
        say(format_args!("{name} is served again."));
        Ok(())
    }

    pub(super) async fn delete(&self, name: &str, moved: bool) -> Result<()> {
        let state = self.state(name).await?;
        if state != State::Incomplete {
            let organization = self.organization(name, None).await?;
            if state == State::Open {
                self.close(&organization, name).await?;
            }
            organization.export("").await?;
            let unfinished = organization.host().unfinished()?;
            if !moved && !unfinished.is_empty() {
                if state == State::Open {
                    self.reopen(name).await?;
                }
                fail!(
                    "{name} still has {}. End the events and tear their environments down first, or say --moved if another service continues with them.",
                    left(&unfinished)
                );
            }
        }
        if !delete_organization(&*self.remote, name).await? {
            fail!("{name} was opened again in the meantime. Nothing was deleted.");
        }
        say(format_args!(
            "Deleted {name}. No other organization gets its name, because AWS accounts can still trust it."
        ));
        Ok(())
    }
}
