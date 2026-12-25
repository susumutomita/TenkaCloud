//! Disruptions that a function of the team's own stack carries out.
//!
//! It is waited for: an asynchronous invocation would be tried again by Lambda after a failure, even
//! after the recovery, and nothing would tell when it ended.

use serde_json::{Value, json};
use tenkacloud_core::engine::{
    AssertCurrent, Discovery, DisruptionDispatch, DisruptionTarget, Observation, Submission,
};

use super::{Sent, rejected, undiscovered, unknown};
use crate::aws::Lambda;

/// A function that may run longer would hold up the other teams.
const LONGEST_SECONDS: i64 = 10;
/// By then an invocation has ended that nobody saw ending, its start and preparation included.
const ENDED_MS: i64 = 90_000;
const DONE: &str = "done:";
const FAILED: &str = "failed:";

/// Only this function may be read and invoked.
pub(super) fn policy(target: &DisruptionTarget) -> Value {
    let DisruptionTarget {
        region, account_id, ..
    } = target;
    let name = &target.inject.target;
    json!([{
        "Effect": "Allow",
        "Action": ["lambda:GetFunctionConfiguration", "lambda:InvokeFunction"],
        "Resource": format!("arn:aws:lambda:{region}:{account_id}:function:{name}"),
    }])
}

pub(super) async fn submit(
    client: &Lambda,
    dispatch: &DisruptionDispatch,
    assert_current: &AssertCurrent,
) -> Submission {
    let name = &dispatch.target;
    match client.timeout_seconds(name).await {
        Ok(seconds) if seconds <= LONGEST_SECONDS => {}
        Ok(seconds) => {
            return rejected(&format!(
                "The function may run for {seconds} seconds. A disruption may take {LONGEST_SECONDS}."
            ));
        }
        Err(_) => return rejected("The function could not be read, so it was not invoked."),
    }
    if assert_current().is_err() {
        return rejected(super::DENIED);
    }
    let payload = Value::Object(dispatch.params.clone()).to_string();
    match client.invoke(name, payload).await {
        Ok(ended) => Submission::Accepted {
            operation_id: format!(
                "{}{}",
                if ended.failed { FAILED } else { DONE },
                ended.request_id
            ),
        },
        Err(error) if error.code.is_some() => {
            rejected(&format!("Lambda refused the invocation: {}", error.fault))
        }
        Err(_) => unknown("The outcome of the invocation is unknown. The function may still run."),
    }
}

pub(super) fn observe(operation_id: &str) -> Observation {
    if operation_id.starts_with(DONE) {
        return Observation::Completed;
    }
    Observation::Failed {
        reason: "The function failed, or nobody saw its end. Its recovery is still required."
            .to_owned(),
    }
}

/// An invocation cannot be looked up, but it is known when it must have ended.
pub(super) fn discover(sent: &Sent<'_>, now: i64) -> Discovery {
    if now < sent.at + ENDED_MS {
        return undiscovered("The invocation may still be running.");
    }
    Discovery::Found {
        operation_id: format!("{FAILED}unseen"),
    }
}
