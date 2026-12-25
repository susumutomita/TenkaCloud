//! Battle disruptions in the team's own account: an SSM command, an update of its stack or one of its
//! functions. Each is tracked to a terminal state; a transport error is never proof that nothing ran.

use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tenkacloud_core::engine::{
    ActionKind, AssertCurrent, Discovery, DisruptionAdapter, DisruptionDispatch, DisruptionTarget,
    Observation, Submission,
};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::authority_unavailable;

use crate::aws::{AssumeRole, CloudFormation, Lambda, OperatorSts, Ssm, session_name};
use crate::sigv4::Credentials;

mod command;
mod function;
mod update;

const TIMEOUT_MS: u64 = 4000;
const UNAVAILABLE: &str = "AWS disruptions are unavailable in simulator mode. Retained operations require recovery in their original supported hosting mode.";
const DENIED: &str = "The role or current environment does not permit this operation.";

fn rejected(reason: &str) -> Submission {
    Submission::Rejected {
        reason: reason.to_owned(),
    }
}

fn unknown(reason: &str) -> Submission {
    Submission::Unknown {
        reason: reason.to_owned(),
    }
}

fn undiscovered(reason: &str) -> Discovery {
    Discovery::Unknown {
        reason: reason.to_owned(),
    }
}

/// One dispatch as it was, or may have been, submitted.
struct Sent<'a> {
    target: &'a DisruptionTarget,
    dispatch: &'a DisruptionDispatch,
    operation_key: &'a str,
    at: i64,
}

pub(crate) struct AwsDisruptions {
    pub sts: OperatorSts,
    pub external_id: String,
    pub authority: Authority,
}

/// Which role carries disruptions out.
pub(crate) enum Authority {
    /// None. Every operation refuses before a request.
    Refused,
    /// One that may run commands and nothing else.
    CommandRole(String),
    /// The one that deployed the stack, narrowed to what this disruption needs.
    DeployRole,
}

impl AwsDisruptions {
    fn reason<'a>(&self, attempted: &'a str) -> &'a str {
        match self.authority {
            Authority::Refused => UNAVAILABLE,
            _ => attempted,
        }
    }

    async fn credentials(&self, target: &DisruptionTarget) -> Result<Credentials> {
        let kind = target.inject.kind;
        // Retained recovery work also needs this capability; a failed job is not sufficient.
        let (role_arn, policy) = match &self.authority {
            Authority::Refused => fail!("{UNAVAILABLE}"),
            Authority::CommandRole(_) if kind != ActionKind::SsmRunCommand => {
                fail!("{UNAVAILABLE}")
            }
            Authority::CommandRole(role) => (role, None),
            Authority::DeployRole => {
                let statement: Value = match kind {
                    ActionKind::SsmRunCommand => command::policy(target),
                    ActionKind::CfnStackUpdate => update::policy(target),
                    ActionKind::LambdaInvoke => function::policy(target),
                };
                let policy = json!({ "Version": "2012-10-17", "Statement": statement });
                (&target.role_arn, Some(policy))
            }
        };
        let request = AssumeRole {
            role_arn,
            session_name: session_name("tc-disruption-", &target.job_id),
            external_id: &self.external_id,
            duration_seconds: 900,
            policy,
        };
        self.sts.assume(request, Some(TIMEOUT_MS)).await?.complete()
    }

    fn commands(&self, target: &DisruptionTarget, credentials: Credentials) -> Ssm {
        Ssm {
            api: self.sts.api.clone(),
            region: target.region.clone(),
            credentials,
            timeout_ms: TIMEOUT_MS,
        }
    }
    fn stacks(&self, target: &DisruptionTarget, credentials: Credentials) -> CloudFormation {
        CloudFormation::fixed(self.sts.api.clone(), target.region.clone(), credentials)
    }
    fn functions(&self, target: &DisruptionTarget, credentials: Credentials) -> Lambda {
        Lambda {
            api: self.sts.api.clone(),
            region: target.region.clone(),
            credentials,
            timeout_ms: TIMEOUT_MS,
        }
    }

    async fn submit(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        assert_current: &AssertCurrent,
    ) -> Submission {
        let Ok(credentials) = self.credentials(target).await else {
            return rejected(self.reason(DENIED));
        };
        match dispatch.kind {
            ActionKind::SsmRunCommand => {
                let client = self.commands(target, credentials);
                command::submit(&client, target, dispatch, operation_key, assert_current).await
            }
            ActionKind::CfnStackUpdate => {
                let client = self.stacks(target, credentials);
                update::submit(&client, target, dispatch, operation_key, assert_current).await
            }
            ActionKind::LambdaInvoke => {
                let client = self.functions(target, credentials);
                function::submit(&client, dispatch, assert_current).await
            }
        }
    }

    async fn observe(&self, target: &DisruptionTarget, operation_id: &str) -> Observation {
        let observed = async {
            Ok::<_, Fault>(match target.inject.kind {
                ActionKind::LambdaInvoke => function::observe(operation_id),
                ActionKind::SsmRunCommand => {
                    let client = self.commands(target, self.credentials(target).await?);
                    command::observe(&client, target, operation_id).await?
                }
                ActionKind::CfnStackUpdate => {
                    let client = self.stacks(target, self.credentials(target).await?);
                    update::observe(&client, target, operation_id).await?
                }
            })
        };
        let unseen = match target.inject.kind {
            ActionKind::SsmRunCommand => {
                "SSM command completion is not known. Missing invocations can be eventually consistent."
            }
            _ => "Its completion is not known.",
        };
        observed.await.unwrap_or_else(|_| Observation::Unknown {
            reason: self.reason(unseen).to_owned(),
        })
    }

    async fn discover(&self, sent: Sent<'_>) -> Discovery {
        let target = sent.target;
        let now = self.sts.api.platform.now();
        let discovered = async {
            Ok::<_, Fault>(match target.inject.kind {
                ActionKind::LambdaInvoke => function::discover(&sent, now),
                ActionKind::SsmRunCommand => {
                    let client = self.commands(target, self.credentials(target).await?);
                    command::discover(&client, &sent, now).await?
                }
                ActionKind::CfnStackUpdate => {
                    let client = self.stacks(target, self.credentials(target).await?);
                    update::discover(&client, &sent, now).await?
                }
            })
        };
        let failed = match target.inject.kind {
            ActionKind::SsmRunCommand => "SSM command discovery failed; recovery remains required.",
            _ => "Its discovery failed; recovery remains required.",
        };
        let discovered = discovered.await;
        discovered.unwrap_or_else(|_| undiscovered(self.reason(failed)))
    }
}

/// Finds the connection that owns a target, for every single operation.
pub(crate) type Route = Rc<dyn Fn(&DisruptionTarget) -> Option<Rc<AwsDisruptions>>>;

pub(crate) struct RoutedDisruptions {
    pub route: Route,
    /// Whether new events are played in accounts whose role may do more than run commands.
    pub every_kind: bool,
}

fn unavailable() -> String {
    authority_unavailable().to_string()
}

#[async_trait(?Send)]
impl DisruptionAdapter for RoutedDisruptions {
    fn runs(&self, kind: ActionKind) -> bool {
        self.every_kind || kind == ActionKind::SsmRunCommand
    }
    async fn submit(
        &self,
        target: &DisruptionTarget,
        dispatch: &DisruptionDispatch,
        operation_key: &str,
        assert_current: AssertCurrent,
    ) -> Submission {
        let Some(owner) = (self.route)(target) else {
            return Submission::Rejected {
                reason: unavailable(),
            };
        };
        owner
            .submit(target, dispatch, operation_key, &assert_current)
            .await
    }
    async fn observe(&self, target: &DisruptionTarget, operation_id: &str) -> Observation {
        let Some(owner) = (self.route)(target) else {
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
        let Some(owner) = (self.route)(target) else {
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
