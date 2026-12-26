//! Reads the stacks that some other program deploys to a simulator of its own, however many.

use std::rc::Rc;

use futures_util::future::join_all;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;
use tenkacloud_core::engine::DeploymentLogOptions;
use tenkacloud_core::error::{Result, refuse_as};
use tenkacloud_core::js::locale_compare;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Transport, within};

use crate::aws::{AwsApi, CloudFormation, Stack, StackEvent};
use crate::logs::{Cursor, LogView, page};
use crate::sigv4::Credentials;

const TIMEOUT_MS: u64 = 20_000;
/// Requests that run at the same time, so that many stacks stay quick to read.
const PARALLEL: usize = 8;

/// A stack that exists, as an answer check finds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadStack {
    pub name: String,
    pub id: String,
    pub region: String,
    pub status: String,
    pub outputs: IndexMap<String, String>,
}

impl ReadStack {
    fn new(stack: Stack, region: &str) -> Option<Self> {
        let id = stack.id.filter(|id| !id.is_empty())?;
        (stack.status != "DELETE_COMPLETE").then(|| Self {
            name: stack.name,
            id,
            region: region.to_owned(),
            status: stack.status,
            outputs: stack.outputs.into_iter().collect(),
        })
    }

    /// Deployed and usable, as CloudFormation itself defines it.
    pub fn deployed(&self) -> bool {
        matches!(
            self.status.as_str(),
            "CREATE_COMPLETE" | "UPDATE_COMPLETE" | "IMPORT_COMPLETE"
        )
    }

    /// In a state that only a new deployment leaves.
    pub fn failed(&self) -> bool {
        self.status.ends_with("_FAILED") || self.status.ends_with("ROLLBACK_COMPLETE")
    }
}

/// One simulator, and the credentials that it handed out.
pub struct StackReader {
    pub origin: String,
    /// The simulator's own region.
    pub region: String,
    pub credentials: Credentials,
    pub transport: Rc<dyn Transport>,
    pub platform: Rc<dyn Platform>,
}

impl StackReader {
    fn client(&self, region: &str) -> CloudFormation {
        let api = AwsApi {
            simulator: Some(self.origin.clone()),
            transport: Rc::clone(&self.transport),
            platform: Rc::clone(&self.platform),
        };
        CloudFormation::fixed(api, region.to_owned(), self.credentials.clone())
    }

    /// Every stack in the simulator's own region and in `regions`, by name.
    pub async fn list(&self, regions: &[String]) -> Result<Vec<ReadStack>> {
        let mut all = vec![self.region.as_str()];
        for region in regions {
            if !all.contains(&region.as_str()) {
                all.push(region);
            }
        }
        let mut found = IndexMap::new();
        for some in all.chunks(PARALLEL) {
            for stacks in join_all(some.iter().map(|region| self.in_region(region))).await {
                found.extend(stacks?.into_iter().map(|stack| (stack.id.clone(), stack)));
            }
        }
        let mut stacks: Vec<ReadStack> = found.into_values().collect();
        stacks.sort_by(|left, right| locale_compare(&left.name, &right.name));
        Ok(stacks)
    }

    async fn in_region(&self, region: &str) -> Result<Vec<ReadStack>> {
        let client = self.client(region);
        let mut stacks = Vec::new();
        let mut token = None;
        loop {
            let answer = async { Ok(client.list(token.as_deref()).await?) };
            let (some, next) = within(&*self.transport, TIMEOUT_MS, answer).await?;
            stacks.extend(some.into_iter().filter_map(|it| ReadStack::new(it, region)));
            if next.is_none() {
                return Ok(stacks);
            }
            token = next;
        }
    }

    /// The events of these stacks in one timeline, newest first.
    pub async fn events(&self, stacks: &[ReadStack]) -> Result<Vec<StackEvent>> {
        let mut events = Vec::new();
        for some in stacks.chunks(PARALLEL) {
            for found in join_all(some.iter().map(|stack| self.of_stack(stack))).await {
                events.extend(found?);
            }
        }
        events.sort_by_key(|event| std::cmp::Reverse(event.timestamp.unwrap_or(0)));
        Ok(events)
    }

    async fn of_stack(&self, stack: &ReadStack) -> Result<Vec<StackEvent>> {
        let client = self.client(&stack.region);
        let mut events = Vec::new();
        let mut token = None;
        loop {
            let answer = async { Ok(client.events(&stack.id, token.as_deref()).await?) };
            let (some, next) = within(&*self.transport, TIMEOUT_MS, answer).await?;
            events.extend(some);
            if next.is_none() {
                return Ok(events);
            }
            token = next;
        }
    }
}

/// The part of a job's timeline that `options` asks for. `events` are all of them, newest first.
pub fn stack_timeline(
    job_id: &str,
    events: &[StackEvent],
    options: &DeploymentLogOptions,
) -> Result<Value> {
    let answer = Cursor::parse(job_id, options.next_token.as_deref())
        .and_then(|cursor| page(job_id, LogView::new(events), cursor, options.limit, None));
    answer.map_err(|_| refuse_as(400, "Invalid deployment log cursor.", "invalid_next_token"))
}
