//! For problem authors: the stack of one problem in an AWS account of their own, without an event.

use std::path::Path;
use std::rc::Rc;

use serde_json::{Map, Value};
use tenkacloud_catalog::{problem_file, read_metadata, runtime_targets};
use tenkacloud_core::cloud::private_output_key;
use tenkacloud_core::clouds::AMAZON;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::to_text;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Transport;

use super::offer::{USUAL_TEMPLATE, declared_parameters, read};
use crate::aws::{AwsApi, CloudFormation, Identity, NewStack, OperatorSts, Stack, StackUpdate};
use crate::engine::{RANDOM_PASSWORD, password};
use crate::sigv4::Credentials;
use crate::validate;

const POLL_MS: u64 = 5_000;
const TIMEOUT_MS: i64 = 60 * 60_000;
/// A stack has its own name in this tag, that of an event of the previous AWS hosting too.
const NAME_TAG: &str = "TenkaCloud:NamePrefix";
const MAKER_TAG: &str = "TenkaCloud:DeployedBy";
const MAKER: &str = "tenkacloud pack deploy";
/// The script that made trials before, and that this hosting still runs for its events.
const EARLIER_MAKER: &str = "deploy-battles.sh";
/// The creation of such a stack failed, so nothing can update it.
const NEVER_CREATED: [&str; 5] = [
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
    "CREATE_FAILED",
    "DELETE_FAILED",
    "REVIEW_IN_PROGRESS",
];

/// What a problem deploys.
pub struct Trial {
    /// The name of its directory, as an event has it.
    problem_id: String,
    template: String,
    declared: Vec<String>,
    given: Map<String, Value>,
}

impl Trial {
    pub fn read(directory: &Path) -> Result<Self> {
        let Ok(path) = directory.canonicalize() else {
            fail!("There is no directory {}.", directory.display());
        };
        let name = path.file_name().and_then(|name| name.to_str());
        let metadata = read_metadata(&path)?;
        let targets = runtime_targets(&metadata).map_err(Fault::internal)?;
        let composite = targets.len() > 1;
        let mut stacks = targets.iter().filter(|target| target.provider == AMAZON);
        let (Some(target), None) = (stacks.next(), stacks.next()) else {
            fail!("{} is not a problem with one stack.", directory.display());
        };
        let Some(template) = problem_file(&path, &target.entry) else {
            fail!("{} names no file of the problem.", target.entry);
        };
        let mut declared = declared_parameters(&template)?;
        let cfn_parameters = metadata.get("cfnParameters").and_then(Value::as_object);
        let given = cfn_parameters.cloned().unwrap_or_default();
        if !composite || target.entry == USUAL_TEMPLATE {
            // An event gives them to the stack whether it takes them or not. Better refused here.
            declared.extend(["NamePrefix", "TenkaCloudAccountId", "ExternalId"].map(str::to_owned));
            declared.extend(given.keys().cloned());
        }
        Ok(Self {
            problem_id: name.unwrap_or_default().to_owned(),
            template: read(&template)?,
            declared,
            given,
        })
    }

    pub fn stack_name(&self, team: &str) -> Result<String> {
        let name = format!("tc-{}-{team}", self.problem_id);
        let word = |word: &str| {
            let known = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            !word.is_empty() && word.bytes().all(known)
        };
        if name.len() > 128 || !name.split('-').all(word) {
            fail!("{name} cannot be the name of a stack: use lowercase words joined by hyphens.");
        }
        Ok(name)
    }
}

/// Whether a trial made the stack, and not an event.
fn from_trial(stack: &Stack, name: &str) -> bool {
    let earlier =
        || stack.tagged(MAKER_TAG, EARLIER_MAKER) && stack.tagged("TenkaCloud:JobId", "unknown");
    stack.tagged(NAME_TAG, name) && (stack.tagged(MAKER_TAG, MAKER) || earlier())
}

/// The stack if a trial made it. No other one is ever touched.
fn own(name: &str, stack: Option<Stack>) -> Result<Option<Stack>> {
    if stack.as_ref().is_some_and(|stack| !from_trial(stack, name)) {
        fail!("Stack {name} is not from a trial, so it stays as it is.");
    }
    Ok(stack)
}

/// The outputs of a stack, without those that only the coordination of its problem reads.
fn shown(mut stack: Stack) -> Vec<(String, String)> {
    stack.outputs.retain(|(key, _)| !private_output_key(key));
    stack.outputs
}

/// The account of a problem author, as the credentials that they work with allow.
pub struct TrialAccount {
    client: CloudFormation,
    pub account: String,
    pub caller: String,
}

impl TrialAccount {
    pub async fn open(
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
        region: &str,
        credentials: Credentials,
    ) -> Result<Self> {
        let api = AwsApi {
            simulator: None,
            transport,
            platform,
        };
        let sts = OperatorSts {
            api,
            region: region.to_owned(),
            operator: Identity::Fixed(credentials),
        };
        let caller = sts.caller().await?;
        if !validate::account(&caller.account) {
            fail!("AWS did not say whose credentials these are.");
        }
        Ok(Self {
            client: CloudFormation::operator(&sts),
            account: caller.account,
            caller: caller.arn,
        })
    }

    /// Creates the stack or brings it up to date, and returns its outputs. `external_id` is what
    /// the roles of the stack ask for; without one it gets a random one that nobody knows.
    pub async fn deploy(
        &self,
        trial: &Trial,
        team: &str,
        external_id: Option<&str>,
    ) -> Result<Vec<(String, String)>> {
        let name = trial.stack_name(team)?;
        if external_id.is_some_and(|id| id.len() < 16) {
            fail!("The ExternalId must have at least 16 characters.");
        }
        let mut earlier = own(&name, self.at_rest(&name).await?)?;
        if let Some(stack) = &earlier
            && NEVER_CREATED.contains(&stack.status.as_str())
        {
            self.delete(&name).await?;
            earlier = None;
        }

        let platform = self.client.platform();
        // A secret stays the same as long as the stack does.
        let known = |key: &str| {
            let stack = earlier.as_ref();
            stack.is_some_and(|stack| stack.parameters.iter().any(|name| name == key))
        };
        let secret = |key: &str| (!known(key)).then(|| password(platform));
        let external_id = match external_id {
            Some(id) => Some(id.to_owned()),
            None => secret("ExternalId"),
        };
        let mut parameters = vec![
            ("NamePrefix".to_owned(), Some(name.clone())),
            ("TenkaCloudAccountId".to_owned(), Some(self.account.clone())),
            ("ExternalId".to_owned(), external_id),
        ];
        for (key, value) in &trial.given {
            let value = match value.as_str() {
                Some(RANDOM_PASSWORD) => secret(key),
                _ => Some(to_text(value)),
            };
            parameters.push((key.clone(), value));
        }
        parameters.retain(|(key, _)| trial.declared.contains(key));

        let token = password(platform);
        if let Some(earlier) = earlier {
            let update = StackUpdate {
                stack: &name,
                template: Some(&trial.template),
                parameters,
                token: &token,
            };
            match self.client.update(update).await {
                Err(error) if error.nothing_to_update() => return Ok(shown(earlier)),
                updated => updated?,
            }
        } else {
            let value = |(key, value): (String, Option<String>)| Some((key, value?));
            let created = NewStack {
                name: &name,
                template: &trial.template,
                parameters: parameters.into_iter().filter_map(value).collect(),
                tags: &[
                    (NAME_TAG, &name),
                    ("TenkaCloud:Problem", &trial.problem_id),
                    ("TenkaCloud:ProblemId", &trial.problem_id),
                    ("TenkaCloud:TeamSlug", team),
                    (MAKER_TAG, MAKER),
                ],
                token: &token,
            };
            self.client.create(created).await?;
        }
        match self.at_rest(&name).await? {
            Some(stack) if ["CREATE_COMPLETE", "UPDATE_COMPLETE"].contains(&&*stack.status) => {
                Ok(shown(stack))
            }
            Some(stack) => {
                let causes = self.causes(&name, &token).await?;
                fail!("Stack {name} ended {}.{causes}", stack.status)
            }
            None => fail!("Stack {name} disappeared."),
        }
    }

    /// Whether there was such a stack to delete.
    pub async fn destroy(&self, trial: &Trial, team: &str, wait: bool) -> Result<bool> {
        let name = trial.stack_name(team)?;
        // It need not wait for a creation that is still under way.
        if own(&name, self.find(&name).await?)?.is_none() {
            return Ok(false);
        }
        if wait {
            self.delete(&name).await?;
        } else {
            self.client.delete(&name).await?;
        }
        Ok(true)
    }

    async fn delete(&self, name: &str) -> Result<()> {
        self.client.delete(name).await?;
        match self.at_rest(name).await? {
            Some(stack) => {
                let reason = stack.reason.unwrap_or_default();
                fail!("Stack {name} is not deleted: {} {reason}", stack.status)
            }
            None => Ok(()),
        }
    }

    async fn find(&self, name: &str) -> Result<Option<Stack>> {
        match self.client.describe(name).await {
            Err(error) if error.does_not_exist() => Ok(None),
            stack => Ok(stack?.filter(|stack| stack.status != "DELETE_COMPLETE")),
        }
    }

    /// The stack once nothing changes it any more.
    async fn at_rest(&self, name: &str) -> Result<Option<Stack>> {
        let platform = self.client.platform();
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
            let (mut events, next) = self.client.events(name, page.as_deref()).await?;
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
