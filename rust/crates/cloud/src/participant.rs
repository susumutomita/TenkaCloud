//! A participant's short-lived viewer credentials. Deploy credentials never leave this module.

use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::bail;
use tenkacloud_core::engine::{AssertCurrent, AwsAccessKind, ParticipantAwsAccess};
use tenkacloud_core::error::{AssumeRoleStage, Fault, Result, refuse_as};
use tenkacloud_core::js::iso;
use tenkacloud_core::model::{Job, Team};

use crate::aws::{AssumeRole, OperatorSts};
use crate::console::{ConsoleIssuer, ConsoleTarget};
use crate::sigv4::Credentials;
use crate::validate;

const SESSION_SECONDS: u32 = 3600;
const STS_TIMEOUT_MS: u64 = 4000;

struct AccessTarget {
    session_name: String,
    account_id: String,
    region: String,
    deploy_role: String,
    viewer_role: String,
    parameter: Option<String>,
    instance: Option<String>,
}

/// The unit's own access target, or nothing when a field is missing or malformed.
fn parse_unit(unit: &Value, session_name: String) -> Option<AccessTarget> {
    let string = |value: Option<&Value>| value?.as_str().map(str::to_owned);
    if unit.get("kind")?.as_str()? != "cloudformation" {
        return None;
    }
    let account_id = string(unit.get("accountId")).filter(|value| validate::account(value))?;
    let region = string(unit.get("region")).filter(|value| validate::region(value))?;
    let deploy_role = string(unit.get("roleArn")).filter(|value| validate::role_arn(value))?;
    let outputs = unit.get("outputs")?;
    let viewer_role = string(outputs.get("ParticipantViewerRoleArn"))
        .filter(|value| validate::role_arn(value))?;
    let optional = |name: &str| match outputs.get(name) {
        None => Some(None),
        Some(Value::String(value)) => Some(Some(value.clone())),
        Some(_) => None,
    };
    Some(AccessTarget {
        session_name,
        account_id,
        region,
        deploy_role,
        viewer_role,
        parameter: optional("ParameterName")?,
        instance: optional("InstanceId")?,
    })
}

fn access_target(job: &Job, team: &Team) -> Result<AccessTarget> {
    let not_ready = |message: &str| refuse_as(409, message, "not_ready");
    let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap_or("null"))
        .map_err(|_| not_ready("This environment has no valid AWS access target."))?;
    let units: Vec<char> = team.team_id.chars().collect();
    let suffix: String = units[units.len().saturating_sub(10)..].iter().collect();
    let target = parse_unit(&unit, format!("tc-{suffix}-{}", job.job_id))
        .ok_or_else(|| not_ready("This environment has no participant viewer role."))?;
    let account_id = &target.account_id;
    let matches = job.team_id == team.team_id
        && job.event_id == team.event_id
        && team.aws.as_ref().is_some_and(|aws| {
            let role = format!("arn:aws:iam::{account_id}:role/{}", aws.role_name);
            aws.account_id == *account_id && target.deploy_role == role
        })
        && target
            .viewer_role
            .starts_with(&format!("arn:aws:iam::{account_id}:role/"))
        && target.viewer_role != target.deploy_role;
    if !matches {
        return Err(not_ready(
            "This environment's AWS access target does not match its team.",
        ));
    }
    Ok(target)
}

pub(crate) struct Access<'a> {
    pub kind: AwsAccessKind,
    pub job: &'a Job,
    pub team: &'a Team,
    pub external_id: &'a str,
    pub sts: &'a OperatorSts,
    pub console: Option<&'a Rc<ConsoleIssuer>>,
    pub assert_current: AssertCurrent,
}

impl Access<'_> {
    async fn assume(
        &self,
        target: &AccessTarget,
        role: &str,
        external_id: &str,
        stage: AssumeRoleStage,
    ) -> Result<Credentials> {
        (self.assert_current)()?;
        let request = AssumeRole {
            role_arn: role,
            session_name: target.session_name.clone(),
            external_id,
            duration_seconds: SESSION_SECONDS,
        };
        let assumed = self
            .sts
            .assume(request, Some(STS_TIMEOUT_MS))
            .await
            .map_err(|_| Fault::AssumeRole(stage))?;
        (self.assert_current)()?;
        let now = self.sts.api.platform.now();
        assumed
            .complete()
            .ok()
            .filter(|credentials| credentials.expiration.is_some_and(|at| at > now))
            .ok_or(Fault::AssumeRole(stage))
    }

    pub(crate) async fn issue(&self) -> Result<ParticipantAwsAccess> {
        if self.kind == AwsAccessKind::Console && self.console.is_none() {
            bail!(409, "console_unavailable" => "This Simulator version does not support participant Console access. Ask the organizer to update Simulator; CLI access remains available.");
        }
        let target = access_target(self.job, self.team)?;
        (self.assert_current)()?;
        // Recheck the competitor connection so removing its bootstrap role still revokes issuance.
        self.assume(
            &target,
            &target.deploy_role,
            self.external_id,
            AssumeRoleStage::Competitor,
        )
        .await?;
        // The problem template trusts the operator account, not the competitor deploy role.
        let viewer = self
            .assume(
                &target,
                &target.viewer_role,
                &self.job.job_id,
                AssumeRoleStage::ParticipantViewer,
            )
            .await?;
        if self.kind == AwsAccessKind::Cli {
            return Ok(ParticipantAwsAccess::Cli {
                credentials: json!({
                    "accessKeyId": viewer.access_key_id,
                    "secretAccessKey": viewer.secret_access_key,
                    "sessionToken": viewer.session_token,
                    "expiration": viewer.expiration.map(iso),
                    "simulator": true,
                    "endpointUrl": self.sts.api.origin(),
                    "region": target.region,
                    "awsAccountId": target.account_id,
                }),
            });
        }
        let parameter = target.parameter.filter(|name| !name.is_empty());
        let console = self.console.and_then(|console| {
            let instance = target
                .instance
                .filter(|id| !id.is_empty() && console.instance);
            let named = parameter
                .map(ConsoleTarget::Parameter)
                .or_else(|| instance.map(ConsoleTarget::Instance));
            Some((console, named?))
        });
        let Some((console, named)) = console else {
            bail!(409, "not_ready" => "This environment has no Simulator Console target.");
        };
        let login_url = console
            .issue(&viewer, &named, &target.region, &self.assert_current)
            .await?;
        (self.assert_current)()?;
        Ok(ParticipantAwsAccess::Console { login_url })
    }
}
