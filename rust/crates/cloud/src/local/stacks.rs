//! Stacks in one account that a command creates, waits for and deletes.

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::aws::{CloudFormation, NewStack, Stack, StackUpdate};
use crate::engine::password;

const POLL_MS: u64 = 5_000;
const TIMEOUT_MS: i64 = 60 * 60_000;
/// The creation of such a stack failed, so nothing can update it.
const NEVER_CREATED: [&str; 5] = [
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
    "CREATE_FAILED",
    "DELETE_FAILED",
    "REVIEW_IN_PROGRESS",
];

/// What a stack has to be like.
pub struct Wanted<'a> {
    pub name: &'a str,
    pub template: &'a str,
    /// One without a value keeps the one it has.
    pub parameters: Vec<(String, Option<String>)>,
    pub tags: &'a [(&'a str, &'a str)],
}

/// Whether nothing but its deletion is left to do with this stack.
pub fn failed(stack: &Stack) -> bool {
    NEVER_CREATED.contains(&stack.status.as_str())
}

pub struct Stacks(pub CloudFormation);

impl Stacks {
    /// The stack, unless its creation failed: then it is deleted.
    pub async fn usable(&self, earlier: Option<Stack>) -> Result<Option<Stack>> {
        if let Some(stack) = earlier.as_ref().filter(|stack| failed(stack)) {
            self.delete(&stack.name).await?;
            return Ok(None);
        }
        Ok(earlier)
    }

    /// Creates the stack, or brings `earlier` up to date, and returns it.
    pub async fn put(&self, wanted: Wanted<'_>, earlier: Option<Stack>) -> Result<Stack> {
        let Wanted {
            name,
            template,
            parameters,
            tags,
        } = wanted;
        let token = password(self.0.platform());
        if let Some(earlier) = earlier {
            let update = StackUpdate {
                stack: name,
                template: Some(template),
                parameters,
                token: &token,
            };
            match self.0.update(update).await {
                Err(error) if error.nothing_to_update() => return Ok(earlier),
                updated => updated?,
            }
        } else {
            let value = |(key, value): (String, Option<String>)| Some((key, value?));
            let created = NewStack {
                name,
                template,
                parameters: parameters.into_iter().filter_map(value).collect(),
                tags,
                token: &token,
            };
            self.0.create(created).await?;
        }
        match self.at_rest(name).await? {
            Some(stack) if ["CREATE_COMPLETE", "UPDATE_COMPLETE"].contains(&&*stack.status) => {
                Ok(stack)
            }
            Some(stack) => {
                let causes = self.causes(name, &token).await?;
                fail!("Stack {name} ended {}.{causes}", stack.status)
            }
            None => fail!("Stack {name} disappeared."),
        }
    }

    pub async fn delete(&self, name: &str) -> Result<()> {
        self.0.delete(name).await?;
        match self.at_rest(name).await? {
            Some(stack) => {
                let reason = stack.reason.unwrap_or_default();
                fail!("Stack {name} is not deleted: {} {reason}", stack.status)
            }
            None => Ok(()),
        }
    }

    pub async fn find(&self, name: &str) -> Result<Option<Stack>> {
        match self.0.describe(name).await {
            Err(error) if error.does_not_exist() => Ok(None),
            stack => Ok(stack?.filter(|stack| stack.status != "DELETE_COMPLETE")),
        }
    }

    /// The stack once nothing changes it any more.
    pub async fn at_rest(&self, name: &str) -> Result<Option<Stack>> {
        let platform = self.0.platform();
        let started = platform.now();
        loop {
            let stack = self.find(name).await?;
            let changes = |stack: &&Stack| {
                // Nobody works on a change set that waits for its review.
                stack.status.ends_with("_IN_PROGRESS") && stack.status != "REVIEW_IN_PROGRESS"
            };
            let Some(busy) = stack.as_ref().filter(changes) else {
                return Ok(stack);
            };
            if platform.now() >= started + TIMEOUT_MS {
                fail!("Stack {name} is still {} after an hour.", busy.status);
            }
            platform.sleep(POLL_MS).await;
        }
    }

    /// Which resources failed in the request with this token, and why.
    async fn causes(&self, name: &str, token: &str) -> Result<String> {
        let (mut causes, mut page) = (Vec::new(), None);
        loop {
            let (mut events, next) = self.0.events(name, page.as_deref()).await?;
            events.retain(|event| event.token.as_deref() == Some(token));
            for event in events.iter().filter(|it| it.status.ends_with("_FAILED")) {
                let (id, kind) = (&event.logical_id, &event.resource_type);
                let reason = event.reason.as_deref().unwrap_or("no reason given");
                causes.push(format!("\n  {id} ({kind}): {reason}"));
            }
            page = next;
            if page.is_none() || events.is_empty() {
                // The first failure is the one that explains the others.
                causes.reverse();
                return Ok(causes.concat());
            }
        }
    }
}
