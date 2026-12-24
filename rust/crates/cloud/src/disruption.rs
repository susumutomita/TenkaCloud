//! Battle disruptions as SSM commands. A submitted command is tracked to a terminal state; a
//! transport error is never proof that it did not run.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tenkacloud_core::engine::{
    AssertCurrent, Discovery, DisruptionAdapter, DisruptionDispatch, DisruptionTarget, Observation,
    Submission,
};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{iso, to_text};
use tenkacloud_core::model::authority_unavailable;

use crate::aws::{AssumeRole, Command, OperatorSts, Ssm};

const TIMEOUT_MS: u64 = 4000;
const UNAVAILABLE: &str = "AWS disruptions are unavailable in simulator mode. Retained operations require recovery in their original supported hosting mode.";
const DEFAULT_DOCUMENT: &str = "AWS-RunShellScript";

type Parameters = BTreeMap<String, Vec<String>>;

fn parameters(dispatch: &DisruptionDispatch) -> Parameters {
    let values = |value: &Value| match value {
        Value::Array(values) => values.iter().map(to_text).collect(),
        value => vec![to_text(value)],
    };
    dispatch
        .params
        .iter()
        .map(|(key, value)| (key.clone(), values(value)))
        .collect()
}

fn instances(target: &DisruptionTarget) -> Vec<String> {
    let mut instances: Vec<String> = target
        .inject
        .target
        .split(',')
        .map(|each| each.trim().to_owned())
        .collect();
    instances.sort();
    instances
}

fn document(dispatch: &DisruptionDispatch) -> &str {
    dispatch
        .document_name
        .as_deref()
        .unwrap_or(DEFAULT_DOCUMENT)
}

/// One dispatch as it was, or may have been, submitted.
struct Sent<'a> {
    target: &'a DisruptionTarget,
    dispatch: &'a DisruptionDispatch,
    operation_key: &'a str,
    at: i64,
}

impl Sent<'_> {
    /// Whether `command` is this exact dispatch, sent no earlier than the recorded attempt.
    fn matches(&self, command: &Command) -> bool {
        let mut sent_to = command.instance_ids.clone().unwrap_or_default();
        sent_to.sort();
        command.comment.as_deref() == Some(self.operation_key)
            && command.document_name.as_deref() == Some(document(self.dispatch))
            && sent_to == instances(self.target)
            && command.parameters.clone().unwrap_or_default() == parameters(self.dispatch)
            && command
                .requested_date_time
                .is_some_and(|at| at * 1000.0 >= (self.at - 1000) as f64)
    }
}

pub(crate) struct SsmDisruptions {
    pub sts: OperatorSts,
    pub external_id: String,
    pub commands: Commands,
}

/// Which role runs commands.
pub(crate) enum Commands {
    /// None. Every operation refuses before a request.
    Refused,
    Role(String),
    /// The one that deployed the stack, narrowed to commands on the targeted servers.
    DeployRole,
}

/// The session of a deploy role in which nothing but this target's commands is allowed.
fn commands_policy(target: &DisruptionTarget) -> Value {
    let DisruptionTarget {
        region, account_id, ..
    } = target;
    let document = |dispatch: &DisruptionDispatch| {
        let name = document(dispatch);
        [
            format!("arn:aws:ssm:{region}::document/{name}"),
            format!("arn:aws:ssm:{region}:{account_id}:document/{name}"),
        ]
    };
    let mut allowed: BTreeSet<String> = [&target.inject, &target.revert]
        .into_iter()
        .flat_map(document)
        .collect();
    let server = |id: String| format!("arn:aws:ec2:{region}:{account_id}:instance/{id}");
    allowed.extend(instances(target).into_iter().map(server));
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": "ssm:SendCommand", "Resource": allowed },
            {
                "Effect": "Allow",
                "Action": ["ssm:GetCommandInvocation", "ssm:ListCommands"],
                "Resource": "*",
            },
        ],
    })
}

impl SsmDisruptions {
    fn reason(&self, attempted: &str) -> String {
        let reason = match self.commands {
            Commands::Refused => UNAVAILABLE,
            _ => attempted,
        };
        reason.to_owned()
    }

    async fn client(&self, target: &DisruptionTarget) -> Result<Ssm> {
        // Retained recovery work also needs this capability; a failed job is not sufficient.
        let (role_arn, policy) = match &self.commands {
            Commands::Refused => fail!("{UNAVAILABLE}"),
            Commands::Role(role) => (role, None),
            Commands::DeployRole => (&target.role_arn, Some(commands_policy(target))),
        };
        let request = AssumeRole {
            role_arn,
            session_name: format!("tc-disruption-{}", target.job_id),
            external_id: &self.external_id,
            duration_seconds: 900,
            policy,
        };
        let assumed = self.sts.assume(request, Some(TIMEOUT_MS)).await?;
        Ok(Ssm {
            api: self.sts.api.clone(),
            region: target.region.clone(),
            credentials: assumed.complete()?,
            timeout_ms: TIMEOUT_MS,
        })
    }

    async fn statuses(&self, target: &DisruptionTarget, operation_id: &str) -> Result<Vec<String>> {
        let client = self.client(target).await?;
        let mut statuses = Vec::new();
        for instance in instances(target) {
            let status = client.invocation_status(operation_id, &instance).await?;
            statuses.push(status.unwrap_or_else(|| "Unknown".to_owned()));
        }
        Ok(statuses)
    }

    /// Command IDs matching the dispatch, and whether the listing was read to its end.
    async fn matching(&self, sent: &Sent<'_>) -> Result<(BTreeSet<String>, bool)> {
        let client = self.client(sent.target).await?;
        let since = iso(sent.at - 60_000);
        let mut found = BTreeSet::new();
        let mut token: Option<String> = None;
        for _ in 0..10 {
            let (commands, next) = client.list_commands(&since, token.as_deref()).await?;
            found.extend(
                commands
                    .into_iter()
                    .filter(|command| sent.matches(command))
                    .filter_map(|command| command.command_id.filter(|id| !id.is_empty())),
            );
            token = next;
            if token.is_none() {
                break;
            }
        }
        Ok((found, token.is_none()))
    }

    async fn submit(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        assert_current: &AssertCurrent,
    ) -> Submission {
        let admitted = async {
            let client = self.client(target).await?;
            assert_current()?;
            Ok::<_, Fault>(client)
        };
        let Ok(client) = admitted.await else {
            let denied = "The role or current environment does not permit this operation.";
            return Submission::Rejected {
                reason: self.reason(denied),
            };
        };
        let input = json!({
            "DocumentName": document(dispatch),
            "InstanceIds": instances(target),
            "Parameters": parameters(dispatch),
            "Comment": operation_key,
            "TimeoutSeconds": 30,
        });
        let unknown = |reason: &str| Submission::Unknown {
            reason: reason.to_owned(),
        };
        match client.send_command(input).await {
            Ok(Some(operation_id)) => Submission::Accepted { operation_id },
            Ok(None) => unknown("SSM returned no command ID. The command may still execute."),
            Err(_) => unknown("SSM submission outcome is unknown. The command may still execute."),
        }
    }

    async fn observe(&self, target: &DisruptionTarget, operation_id: &str) -> Observation {
        let Ok(statuses) = self.statuses(target, operation_id).await else {
            let unseen = "SSM command completion is not known. Missing invocations can be eventually consistent.";
            return Observation::Unknown {
                reason: self.reason(unseen),
            };
        };
        let terminal = ["Success", "Failed", "Cancelled", "TimedOut"];
        if statuses.iter().all(|status| status == "Success") {
            Observation::Completed
        } else if statuses
            .iter()
            .all(|status| terminal.contains(&status.as_str()))
        {
            Observation::Failed {
                reason: "SSM reported a failed, cancelled or timed-out command. Its recovery command is still required."
                    .to_owned(),
            }
        } else {
            Observation::Pending
        }
    }

    async fn discover(&self, sent: Sent<'_>) -> Discovery {
        let unknown = |reason: &str| Discovery::Unknown {
            reason: reason.to_owned(),
        };
        let Ok((mut found, complete)) = self.matching(&sent).await else {
            let failed = "SSM command discovery failed; recovery remains required.";
            return unknown(&self.reason(failed));
        };
        if found.len() > 1 {
            return unknown("Multiple matching SSM commands require operator recovery.");
        }
        match found.pop_first().filter(|_| complete) {
            Some(operation_id) => Discovery::Found { operation_id },
            None => unknown(
                "The original SSM command has not been identified. No retry or completed recovery can be claimed.",
            ),
        }
    }
}

/// Finds the connection that owns a target, for every single operation.
pub(crate) type Route = Rc<dyn Fn(&DisruptionTarget) -> Option<Rc<SsmDisruptions>>>;

pub(crate) struct RoutedDisruptions(pub Route);

fn unavailable() -> String {
    authority_unavailable().to_string()
}

#[async_trait(?Send)]
impl DisruptionAdapter for RoutedDisruptions {
    async fn submit(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        assert_current: AssertCurrent,
    ) -> Submission {
        let Some(owner) = (self.0)(target) else {
            return Submission::Rejected {
                reason: unavailable(),
            };
        };
        owner
            .submit(target, dispatch, operation_key, &assert_current)
            .await
    }
    async fn observe(&self, target: &DisruptionTarget, operation_id: &str) -> Observation {
        let Some(owner) = (self.0)(target) else {
            return Observation::Unknown {
                reason: unavailable(),
            };
        };
        owner.observe(target, operation_id).await
    }
    async fn discover(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        sent_at: i64,
    ) -> Discovery {
        let Some(owner) = (self.0)(target) else {
            return Discovery::Unknown {
                reason: unavailable(),
            };
        };
        owner
            .discover(Sent {
                target,
                dispatch,
                operation_key,
                at: sent_at,
            })
            .await
    }
}
