//! Disruptions that change parameters of the team's own stack, without another template.

use serde_json::{Value, json};
use tenkacloud_core::engine::{
    AssertCurrent, Discovery, DisruptionDispatch, DisruptionTarget, Observation, Submission,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::to_text;

use super::{Sent, rejected, undiscovered, unknown};
use crate::aws::{AwsError, CloudFormation, StackUpdate};

/// The operation of a stack that already was as it should become.
const UNCHANGED: &str = "unchanged";
/// How many pages of events are read before the start of an update counts as not found.
const PAGES: usize = 20;

/// Directly, only this stack may be updated and read. What the update itself changes is for
/// CloudFormation to do in the name of the same role.
pub(super) fn policy(target: &DisruptionTarget) -> Value {
    json!([
        {
            "Effect": "Allow",
            "Action": [
                "cloudformation:DescribeStackEvents",
                "cloudformation:DescribeStacks",
                "cloudformation:UpdateStack",
            ],
            "Resource": target.stack_id,
        },
        {
            "Effect": "Allow",
            "Action": "*",
            "Resource": "*",
            "Condition": {
                "ForAnyValue:StringEquals": { "aws:CalledVia": "cloudformation.amazonaws.com" },
            },
        },
    ])
}

/// Whether CloudFormation certainly did not take the update.
fn refused(error: &AwsError) -> bool {
    // The other operation of that token is this one, sent before.
    error.refused && error.code.as_deref() != Some("TokenAlreadyExistsException")
}

pub(super) async fn submit(
    client: &CloudFormation,
    target: &DisruptionTarget,
    dispatch: &DisruptionDispatch,
    operation_key: &str,
    assert_current: &AssertCurrent,
) -> Submission {
    let Ok(Some(stack)) = client.describe(&target.stack_id).await else {
        return rejected("The team's stack could not be read, so it was not updated.");
    };
    let known = |key: &String| stack.parameters.iter().any(|(name, _)| name == key);
    if let Some(key) = dispatch.params.keys().find(|key| !known(key)) {
        return rejected(&format!("The team's stack has no parameter {key}."));
    }
    // A parameter that is not named would fall back to the default value of the template.
    let value = |(key, _): (String, String)| {
        let changed = dispatch.params.get(&key).map(to_text);
        (key, changed)
    };
    let update = StackUpdate {
        stack: &target.stack_id,
        template: None,
        parameters: stack.parameters.into_iter().map(value).collect(),
        token: operation_key,
    };
    if assert_current().is_err() {
        return rejected(super::DENIED);
    }
    let accepted = |operation_id: &str| Submission::Accepted {
        operation_id: operation_id.to_owned(),
    };
    match client.update(update).await {
        Ok(()) => accepted(operation_key),
        // To the recovery it is the proof it looks for; an injection without effect is none.
        Err(error) if error.nothing_to_update() && *dispatch == target.revert => {
            accepted(UNCHANGED)
        }
        Err(error) if error.nothing_to_update() && refused(&error) => {
            rejected("The team's stack already has these parameters, so nothing was changed.")
        }
        Err(error) if refused(&error) => rejected(&format!(
            "CloudFormation refused the update: {}",
            error.fault
        )),
        Err(_) => unknown("The outcome of the stack update is unknown. It may still take place."),
    }
}

/// By then CloudFormation shows the beginning of every update that it took.
const SHOWN_MS: i64 = 120_000;

/// The latest status of the whole stack in the update with this token, if it began, and whether
/// every event since then was read.
async fn status(
    client: &CloudFormation,
    target: &DisruptionTarget,
    token: &str,
    since: i64,
) -> Result<(Option<String>, bool)> {
    let mut page: Option<String> = None;
    for _ in 0..PAGES {
        let (events, next) = client.events(&target.stack_id, page.as_deref()).await?;
        // Its nested stacks report the same type, but never the ID of this one.
        let own = events.iter().find(|event| {
            event.token.as_deref() == Some(token)
                && event.physical_id.as_deref() == Some(&target.stack_id)
        });
        if let Some(event) = own {
            return Ok((Some(event.status.clone()), true));
        }
        let earlier = |at: Option<i64>| at.is_some_and(|at| at < since);
        let past = events.last().is_some_and(|event| earlier(event.timestamp));
        page = next.filter(|_| !past);
        if page.is_none() {
            return Ok((None, true));
        }
    }
    Ok((None, false))
}

pub(super) async fn observe(
    client: &CloudFormation,
    target: &DisruptionTarget,
    operation_id: &str,
) -> Result<Observation> {
    if operation_id == UNCHANGED {
        return Ok(Observation::Completed);
    }
    let (status, _) = status(client, target, operation_id, target.deployed_at).await?;
    Ok(match status.as_deref() {
        Some("UPDATE_COMPLETE") => Observation::Completed,
        Some(
            status @ ("UPDATE_FAILED" | "UPDATE_ROLLBACK_COMPLETE" | "UPDATE_ROLLBACK_FAILED"),
        ) => Observation::Failed {
            reason: format!("The stack update ended {status}. Its recovery is still required."),
        },
        // It also cleans up before it takes another update.
        _ => Observation::Pending,
    })
}

pub(super) async fn discover(
    client: &CloudFormation,
    sent: &Sent<'_>,
    now: i64,
) -> Result<Discovery> {
    let status = status(client, sent.target, sent.operation_key, sent.at - 60_000).await?;
    Ok(match status {
        (Some(_), _) => Discovery::Found {
            operation_id: sent.operation_key.to_owned(),
        },
        (None, true) if now >= sent.at + SHOWN_MS => Discovery::Settled,
        (None, _) => undiscovered(
            "The original stack update has not been identified. No retry or completed recovery can be claimed.",
        ),
    })
}
