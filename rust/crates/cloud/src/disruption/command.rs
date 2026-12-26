//! Disruptions that run an SSM command on the team's own servers.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tenkacloud_core::engine::{
    AssertCurrent, Discovery, DisruptionDispatch, DisruptionTarget, Observation, Submission,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::{iso, to_text};

use super::{Sent, rejected, undiscovered, unknown};
use crate::aws::{Command, Ssm};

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

/// Whether `command` is this exact dispatch, sent no earlier than the recorded attempt.
fn matches(sent: &Sent<'_>, command: &Command) -> bool {
    let mut sent_to = command.instance_ids.clone().unwrap_or_default();
    sent_to.sort();
    command.comment.as_deref() == Some(sent.operation_key)
        && command.document_name.as_deref() == Some(document(sent.dispatch))
        && sent_to == instances(sent.target)
        && command.parameters.clone().unwrap_or_default() == parameters(sent.dispatch)
        && command
            .requested_date_time
            .is_some_and(|at| at * 1000.0 >= (sent.at - 1000) as f64)
}

/// A session in which nothing but this target's commands is allowed.
pub(super) fn policy(target: &DisruptionTarget) -> Value {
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
    json!([
        { "Effect": "Allow", "Action": "ssm:SendCommand", "Resource": allowed },
        {
            "Effect": "Allow",
            "Action": ["ssm:GetCommandInvocation", "ssm:ListCommands"],
            "Resource": "*",
        },
    ])
}

pub(super) async fn submit(
    client: &Ssm,
    target: &DisruptionTarget,
    dispatch: &DisruptionDispatch,
    operation_key: &str,
    assert_current: &AssertCurrent,
) -> Submission {
    if assert_current().is_err() {
        return rejected(super::DENIED);
    }
    let input = json!({
        "DocumentName": document(dispatch),
        "InstanceIds": instances(target),
        "Parameters": parameters(dispatch),
        "Comment": operation_key,
        "TimeoutSeconds": 30,
    });
    match client.send_command(input).await {
        Ok(Some(operation_id)) => Submission::Accepted { operation_id },
        Ok(None) => unknown("SSM returned no command ID. The command may still execute."),
        Err(error) if error.refused => {
            rejected(&format!("SSM refused the command: {}", error.fault))
        }
        Err(_) => unknown("SSM submission outcome is unknown. The command may still execute."),
    }
}

async fn statuses(
    client: &Ssm,
    target: &DisruptionTarget,
    operation_id: &str,
) -> Result<Vec<String>> {
    let mut statuses = Vec::new();
    for instance in instances(target) {
        let status = client.invocation_status(operation_id, &instance).await?;
        statuses.push(status.unwrap_or_else(|| "Unknown".to_owned()));
    }
    Ok(statuses)
}

pub(super) async fn observe(
    client: &Ssm,
    target: &DisruptionTarget,
    operation_id: &str,
) -> Result<Observation> {
    let statuses = statuses(client, target, operation_id).await?;
    let terminal = ["Success", "Failed", "Cancelled", "TimedOut"];
    let ended = |status: &String| terminal.contains(&status.as_str());
    Ok(if statuses.iter().all(|status| status == "Success") {
        Observation::Completed
    } else if statuses.iter().all(ended) {
        Observation::Failed {
            reason: "SSM reported a failed, cancelled or timed-out command. Its recovery command is still required."
                .to_owned(),
        }
    } else {
        Observation::Pending
    })
}

/// By then SSM lists every command that it took.
const LISTED_MS: i64 = 120_000;

pub(super) async fn discover(client: &Ssm, sent: &Sent<'_>, now: i64) -> Result<Discovery> {
    let since = iso(sent.at - 60_000);
    let mut found = BTreeSet::new();
    let mut token: Option<String> = None;
    for _ in 0..10 {
        let (commands, next) = client.list_commands(&since, token.as_deref()).await?;
        found.extend(
            commands
                .into_iter()
                .filter(|command| matches(sent, command))
                .filter_map(|command| command.command_id.filter(|id| !id.is_empty())),
        );
        token = next;
        if token.is_none() {
            break;
        }
    }
    if found.len() > 1 {
        return Ok(undiscovered(
            "Multiple matching SSM commands require operator recovery.",
        ));
    }
    let complete = token.is_none();
    Ok(match found.pop_first().filter(|_| complete) {
        Some(operation_id) => Discovery::Found { operation_id },
        None if complete && now >= sent.at + LISTED_MS => Discovery::Settled,
        None => undiscovered(
            "The original SSM command has not been identified. No retry or completed recovery can be claimed.",
        ),
    })
}
