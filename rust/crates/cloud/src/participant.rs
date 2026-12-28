//! A participant's short-lived viewer credentials. Deploy credentials never leave this module.

use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::bail;
use tenkacloud_core::cloud::is_console_page;
use tenkacloud_core::engine::{
    AWS_SESSION_SECONDS, AssertCurrent, AwsAccessKind, ParticipantAwsAccess, TerminalHandlers,
    TerminalProcess,
};
use tenkacloud_core::error::{AssumeRoleStage, Fault, Result, refuse_as};
use tenkacloud_core::js::iso;
use tenkacloud_core::model::{Job, Team};

use crate::aws::{
    AssumeRole, CloudFormation, CredentialsProvider, OperatorSts, SimulatorApi, session_name,
};
use crate::console::{ConsoleIssuer, ConsoleTarget};
use crate::guests::Machines;
use crate::sigv4::Credentials;
use crate::validate;
use tenkacloud_https::message::{Request, within};
use url::Url;

const STS_TIMEOUT_MS: u64 = 4000;
const SIGN_IN_TIMEOUT_MS: u64 = 10_000;
/// The role of every problem template that participants use.
pub(crate) const VIEWER_ROLE: &str = "ParticipantViewerRole";

struct AccessTarget {
    session_name: String,
    account_id: String,
    region: String,
    deploy_role: String,
    viewer_role: String,
    stack_name: String,
    stack_id: String,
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
        stack_name: string(unit.get("stackName")).unwrap_or_default(),
        stack_id: string(unit.get("stackId")).unwrap_or_default(),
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
    let target = parse_unit(&unit, session_name(&format!("tc-{suffix}-"), &job.job_id))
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

/// Allows only to look up one stack's own resources.
fn lookup_policy(stack_id: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "cloudformation:DescribeStackResource",
            "Resource": stack_id,
        }],
    })
}

/// Allows what the role itself does, but nothing from the moment `until`.
fn deadline_policy(until: i64) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": "*", "Resource": "*" },
            {
                "Effect": "Deny",
                "Action": "*",
                "Resource": "*",
                "Condition": { "DateGreaterThanEquals": { "aws:CurrentTime": iso(until) } },
            },
        ],
    })
}

/// A Console address as AWS's sign-in expects it, with the given parameters.
fn federation(parameters: &[(&str, &str)]) -> Result<Url> {
    Url::parse_with_params("https://signin.aws.amazon.com/federation", parameters)
        .map_err(|_| Fault::internal("The AWS sign-in address is invalid."))
}

pub(crate) struct Access<'a> {
    pub simulator: Option<&'a SimulatorApi>,
    pub kind: AwsAccessKind,
    pub job: &'a Job,
    pub team: &'a Team,
    pub external_id: &'a str,
    pub sts: &'a OperatorSts,
    pub console: Option<&'a Rc<ConsoleIssuer>>,
    pub until: i64,
    pub assert_current: AssertCurrent,
}

/// One role session, before it was asked for.
struct Session<'a> {
    role: &'a str,
    external_id: &'a str,
    stage: AssumeRoleStage,
    policy: Option<Value>,
}

impl Access<'_> {
    async fn assume(&self, target: &AccessTarget, session: Session<'_>) -> Result<Credentials> {
        (self.assert_current)()?;
        let stage = session.stage;
        let request = AssumeRole {
            role_arn: session.role,
            session_name: target.session_name.clone(),
            external_id: session.external_id,
            duration_seconds: AWS_SESSION_SECONDS,
            policy: session.policy,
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

    /// Whether the viewer role that an output names is really the one of this team's stack.
    async fn owns_viewer(&self, target: &AccessTarget, deployer: Credentials) -> Result<bool> {
        let guard = Rc::clone(&self.assert_current);
        let provider: CredentialsProvider = Rc::new(move || {
            let deployer = deployer.clone();
            Box::pin(async move { Ok(deployer) })
        });
        let api = self.sts.api.clone();
        let client = CloudFormation::session(
            api,
            target.region.clone(),
            provider,
            Rc::new(move || guard()),
        );
        let found = client.resource(&target.stack_id, VIEWER_ROLE).await;
        let found = found.map_err(|_| Fault::AssumeRole(AssumeRoleStage::Competitor))?;
        let role = format!(
            "arn:aws:iam::{}:role/{}",
            target.account_id, found.physical_id
        );
        Ok(found.stack_id == target.stack_id
            && found.logical_id == VIEWER_ROLE
            && found.resource_type == "AWS::IAM::Role"
            && ["CREATE_COMPLETE", "UPDATE_COMPLETE"].contains(&&*found.status)
            && role == target.viewer_role)
    }

    /// A participant's own session in AWS, with a sign-in to its Console if asked for.
    async fn issue_amazon(&self, target: &AccessTarget) -> Result<ParticipantAwsAccess> {
        let AccessTarget {
            account_id, region, ..
        } = target;
        let not_ready = || {
            refuse_as(
                409,
                "This environment's AWS access target does not match its team.",
                "not_ready",
            )
        };
        let stack = format!(
            "arn:aws:cloudformation:{region}:{account_id}:stack/{}/",
            target.stack_name
        );
        let viewer = format!("arn:aws:iam::{account_id}:role/tc-");
        if !target.stack_id.starts_with(&stack) || !target.viewer_role.starts_with(&viewer) {
            return Err(not_ready());
        }
        let page = self.page(region)?;
        // Removing the competitor role still revokes issuance.
        let deployer = Session {
            role: &target.deploy_role,
            external_id: self.external_id,
            stage: AssumeRoleStage::Competitor,
            policy: Some(lookup_policy(&target.stack_id)),
        };
        let deployer = self.assume(target, deployer).await?;
        if !self.owns_viewer(target, deployer).await? {
            return Err(not_ready());
        }
        let viewer = Session {
            role: &target.viewer_role,
            external_id: &self.job.job_id,
            stage: AssumeRoleStage::ParticipantViewer,
            policy: Some(deadline_policy(self.until)),
        };
        let viewer = self.assume(target, viewer).await?;
        if let Some(page) = page {
            let login_url = self.sign_in(&viewer, &page).await?;
            (self.assert_current)()?;
            return Ok(ParticipantAwsAccess::Console { login_url });
        }
        let expiration = viewer.expiration.map(|at| iso(at.min(self.until)));
        Ok(ParticipantAwsAccess::Cli {
            credentials: json!({
                "accessKeyId": viewer.access_key_id,
                "secretAccessKey": viewer.secret_access_key,
                "sessionToken": viewer.session_token,
                "expiration": expiration,
                "region": region,
                "awsAccountId": account_id,
            }),
        })
    }

    /// The page of the Console where the participant begins, if the Console was asked for. A
    /// request names only an output of the environment, never an address.
    fn page(&self, region: &str) -> Result<Option<String>> {
        let AwsAccessKind::Console { output } = &self.kind else {
            return Ok(None);
        };
        let Some(output) = output else {
            return Ok(Some(format!(
                "https://{region}.console.aws.amazon.com/console/home?region={region}"
            )));
        };
        let unit = self.job.unit.as_deref().unwrap_or("null");
        let unit: Value = serde_json::from_str(unit).unwrap_or_default();
        let page = unit["outputs"][output].as_str();
        let Some(page) = page.filter(|page| is_console_page(page)) else {
            bail!(400, "invalid_output" => "This output is not a page of the AWS Console.");
        };
        Ok(Some(page.to_owned()))
    }

    async fn sign_in(&self, viewer: &Credentials, page: &str) -> Result<String> {
        let session = json!({
            "sessionId": viewer.access_key_id,
            "sessionKey": viewer.secret_access_key,
            "sessionToken": viewer.session_token,
        });
        let failed = || {
            refuse_as(
                502,
                "AWS Console sign-in could not be issued. Try again.",
                "federation_endpoint_failed",
            )
        };
        let session = session.to_string();
        let asked = federation(&[("Action", "getSigninToken"), ("Session", &session)])?;
        let transport = &self.sts.api.transport;
        // The cause could quote the address, which holds the credentials.
        let answer = within(&**transport, SIGN_IN_TIMEOUT_MS, async {
            let response = transport.send(Request::get(asked)).await?;
            if !response.ok() {
                return Err(failed());
            }
            response.json(64 * 1024).await
        });
        let answer = answer.await.map_err(|_| failed())?;
        let token = answer["SigninToken"].as_str().unwrap_or_default();
        if token.is_empty() {
            return Err(failed());
        }
        let login = federation(&[
            ("Action", "login"),
            ("Issuer", "https://tenkacloud.example/portal"),
            ("Destination", page),
            ("SigninToken", token),
        ])?;
        Ok(login.into())
    }

    /// The participant's session on a Simulator.
    async fn viewer(&self, target: &AccessTarget) -> Result<Credentials> {
        // Recheck the competitor connection so removing its bootstrap role still revokes issuance.
        let deployer = Session {
            role: &target.deploy_role,
            external_id: self.external_id,
            stage: AssumeRoleStage::Competitor,
            policy: None,
        };
        self.assume(target, deployer).await?;
        // The problem template trusts the operator account, not the competitor deploy role.
        let viewer = Session {
            role: &target.viewer_role,
            external_id: &self.job.job_id,
            stage: AssumeRoleStage::ParticipantViewer,
            policy: None,
        };
        self.assume(target, viewer).await
    }

    /// A shell in the team's own machine, with the rights of the participant's own session.
    pub(crate) async fn terminal(
        &self,
        machines: &dyn Machines,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let target = access_target(self.job, self.team)?;
        let viewer = self.viewer(&target).await?;
        let instance = target.instance.unwrap_or_default();
        let shell = machines.terminal(&viewer, &target.region, &instance, handlers);
        let shell = shell.await?;
        (self.assert_current)().inspect_err(|_| shell.kill())?;
        Ok(shell)
    }

    pub(crate) async fn issue(&self) -> Result<ParticipantAwsAccess> {
        if self.simulator.is_some() && self.kind != AwsAccessKind::Cli && self.console.is_none() {
            bail!(409, "console_unavailable" => "This Simulator version does not support participant Console access. Ask the organizer to update Simulator; CLI access remains available.");
        }
        let target = access_target(self.job, self.team)?;
        (self.assert_current)()?;
        let Some(simulator) = self.simulator else {
            return self.issue_amazon(&target).await;
        };
        let viewer = self.viewer(&target).await?;
        if self.kind == AwsAccessKind::Cli {
            return Ok(ParticipantAwsAccess::Cli {
                credentials: json!({
                    "accessKeyId": viewer.access_key_id,
                    "secretAccessKey": viewer.secret_access_key,
                    "sessionToken": viewer.session_token,
                    "expiration": viewer.expiration.map(iso),
                    "simulator": true,
                    "endpointUrl": simulator.origin(),
                    "region": target.region,
                    "awsAccountId": target.account_id,
                }),
            });
        }
        let parameter = target.parameter.filter(|name| !name.is_empty());
        let console = self.console.and_then(|console| {
            let instance = target.instance.as_deref();
            let instance = instance.filter(|id| !id.is_empty() && console.instance);
            let named = parameter.as_deref().map(ConsoleTarget::Parameter);
            Some((console, named.or(instance.map(ConsoleTarget::Instance))?))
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
