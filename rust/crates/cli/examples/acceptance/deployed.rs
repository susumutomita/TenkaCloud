//! The same competition on a service that its operator deployed, in accounts of their own. It gets
//! nothing but addresses and the organizer keys of two organizations, so it also fits a rehearsal.

use std::time::{Duration, Instant};

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::PATIENCE;
use crate::event::{Site, battle, hello, hidden, refused, rematch, unattended, verify};
use crate::load::{Match, hold};

/// How often the platform fires the schedule of a service.
const SCHEDULE: Duration = Duration::from_secs(60);
/// How long the secret is that an organizer key ends with.
const SECRET: usize = 43;

pub struct Deployed {
    pub admin: String,
    pub participant: String,
    /// A registered AWS account for the problem with a parameter.
    pub account: Option<String>,
}

/// The name of the organization, with what separates it from the secret, and the secret.
fn key(name: &str) -> Result<(String, String)> {
    // An argument would show in the list of processes.
    let key = std::env::var(name).unwrap_or_default();
    let middle = key.len().checked_sub(SECRET);
    match middle.and_then(|middle| key.split_at_checked(middle)) {
        Some((organization, secret)) if organization.ends_with('-') => {
            Ok((organization.to_owned(), secret.to_owned()))
        }
        _ => fail!("Set {name} to the organizer key of an organization of this service."),
    }
}

impl Deployed {
    pub async fn compete(&self, load: Option<Duration>) -> Result<()> {
        let (organization, secret) = key("TENKACLOUD_ORGANIZER_KEY")?;
        let (other, its_secret) = key("TENKACLOUD_NEIGHBOR_KEY")?;
        if organization == other {
            fail!("Both keys belong to one organization.");
        }
        let mut site = self.enter(&format!("{organization}{secret}")).await?;
        if let Some(account) = &self.account {
            site.account.clone_from(account);
        }
        let before = site.events().await?;
        let done = match load {
            Some(time) => self.carry(&site, time).await,
            None => {
                refused(&self.admin, &format!("{other}{secret}")).await?;
                let neighbor = self.enter(&format!("{other}{its_secret}")).await?;
                self.play(&site, &neighbor).await
            }
        };
        // Whatever went wrong, nothing that this began may go on costing money.
        let cleared = clear(&site, &before).await;
        if let Err(error) = &cleared {
            eprintln!("Something is left. Tear it down in the console: {error}");
        }
        done.and(cleared)
    }

    async fn enter(&self, key: &str) -> Result<Site> {
        Site::enter(self.admin.clone(), self.participant.clone(), key).await
    }

    async fn play(&self, site: &Site, neighbor: &Site) -> Result<()> {
        if self.account.is_some() {
            verify(site).await?;
        }
        let mut events = vec![battle(site).await?];
        rematch(site, &events[0]).await?;
        if self.account.is_some() {
            events.push(hello(site).await?);
        }
        for event in &events {
            hidden(event, neighbor).await?;
        }
        println!("by its schedule alone");
        unattended(site, SCHEDULE).await?;
        for event in &events {
            println!("{} is torn down", event.problem);
            event.tear_down(site).await?;
        }
        Ok(())
    }

    /// 100 people at once in 20 teams.
    async fn carry(&self, site: &Site, time: Duration) -> Result<()> {
        let matches = [Match::begin(site, 20).await?];
        hold(&matches, std::slice::from_ref(&self.participant), 5, time).await
    }
}

/// Tears down every event that was not there `before`, and waits until nothing of it is left.
async fn clear(site: &Site, before: &[(String, String)]) -> Result<()> {
    let mut left = Vec::new();
    for (id, _) in site.events().await? {
        if before.iter().any(|(known, _)| *known == id) {
            continue;
        }
        if let Err(error) = remove(site, &id).await {
            left.push(format!("event {id}: {error}"));
        }
    }
    if !left.is_empty() {
        fail!("{}", left.join(" "));
    }
    Ok(())
}

async fn remove(site: &Site, id: &str) -> Result<()> {
    let path = format!("/api/events/{id}");
    let began = Instant::now();
    loop {
        let event = site.organize("GET", &path, Value::Null).await?;
        let environments = event["deploymentsByProblem"].as_object();
        let environments = environments
            .into_iter()
            .flat_map(|problems| problems.values());
        let environments = environments.filter_map(Value::as_array).flatten();
        let left = environments.filter_map(|environment| environment["status"].as_str());
        let left: Vec<&str> = left.filter(|status| *status != "DELETED").collect();
        let begun = event["status"] == "TEARDOWN";
        if begun && left.is_empty() {
            return Ok(());
        }
        // It refuses while something else still happens to the event, and what failed is tried
        // again.
        let mut refused = None;
        if !begun || left.contains(&"FAILED") {
            println!("the event {id} is torn down");
            refused = site.organize("DELETE", &path, Value::Null).await.err();
        }
        if began.elapsed() > PATIENCE {
            let why = refused.map_or_else(String::new, |refused| format!(" ({refused})"));
            fail!("its environments are {left:?}{why}.");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
