//! A host whose exercises run in competitors' own AWS accounts.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{
    ACCESS_KEY, ACCOUNT, COMPETITOR, COMPETITOR_ROLE, Call, Creation, DEPLOY_ROLE, JOB_TAG,
    OPERATOR, REGION, Simulator, failure, parameters,
};
use support::{Stage, amazon, fault, platform, refusal, run};
use tenkacloud_cloud::AmazonSettings;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::iso;
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_https::message::Transport;

const ID: &str = "hello-world";
const BATTLE: &str = "hello-world-battle";
const HOUR: i64 = 3_600_000;

fn access(kind: &str, job: &Job) -> String {
    format!("/portal/me/{kind}?jobId={}", job.job_id)
}

fn policy(call: &Call) -> Value {
    serde_json::from_str(call.field("Policy")).unwrap_or(Value::Null)
}

fn service(name: &str) -> String {
    format!("https://{name}.{REGION}.amazonaws.com")
}

#[test]
fn a_team_plays_in_its_own_account() {
    run(async {
        let stage = Stage::amazon().await?;
        let accounts = "/admin/competitor-accounts";
        for refused in [OPERATOR, "12345"] {
            let body = json!({ "awsAccountId": refused });
            assert_eq!(refusal(stage.admin("POST", accounts, body).await).0.0, 422);
        }
        // What the account's owner enters in the bootstrap template.
        let body = json!({ "awsAccountId": COMPETITOR });
        let shown = stage.admin("POST", accounts, body).await?.body;
        assert_eq!(shown["tenkaCloudAccountId"], OPERATOR);
        assert_eq!(
            shown["competitorRoleName"],
            "TenkaCloud-CompetitorDeploy-Role"
        );
        let external_id = shown["externalId"].as_str().unwrap();
        assert!(shown.get("simulator").is_none());
        let verify = format!("{accounts}/{COMPETITOR}/verify");
        let before = stage.simulator.roles.take();
        assert!(stage.admin("POST", &verify, Value::Null).await.is_err());
        *stage.simulator.roles.borrow_mut() = before;
        stage.simulator.take();
        stage.admin("POST", &verify, Value::Null).await?;
        let verified = stage.simulator.take();
        assert!(verified.iter().all(|call| call.origin == service("sts")));
        assert_eq!(verified[0].field("RoleArn"), COMPETITOR_ROLE);
        assert_eq!(verified[0].field("ExternalId"), external_id);
        assert_eq!(verified[0].caller, "operator");
        // Without the right ExternalId the role trusts nobody.
        assert!(!verified[0].field("ExternalId").is_empty() && verified[0].caller == "operator");

        let (event, teams) = stage.create(&[ID], &["red", "blue"]).await?;
        stage.deploy(&event).await?;
        stage.begin(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"; 2]);
        let created = stage.simulator.made("CreateStack");
        let job = stage.job(&teams[0], ID);
        let own = created
            .iter()
            .find(|call| call.field("Tags.member.1.Value") == job.job_id)
            .unwrap();
        assert_eq!(own.origin, service("cloudformation"));
        assert_eq!(own.caller, COMPETITOR_ROLE);
        assert_eq!(own.field("ClientRequestToken"), job.job_id);
        assert_eq!(parameters(own)["TenkaCloudAccountId"], OPERATOR);
        assert_eq!(parameters(own)["ExternalId"], job.job_id);

        stage.simulator.take();
        let me = stage.get(&teams[0], "/portal/me").await?;
        let problem = &me["problems"][0];
        assert_eq!(problem["awsAccountId"], COMPETITOR);
        assert!(problem.get("consoleKind").is_none());
        assert_eq!(
            problem["accessCapabilities"],
            json!(["console", "cli-credentials"])
        );
        assert!(problem["stackOutputs"]["ParameterConsoleUrl"].is_string());
        assert!(!me.to_string().contains("TC{"));
        // An open page never asks AWS; the log that is open does.
        assert!(stage.simulator.take().is_empty());
        let logs = format!("/portal/me/deploy-logs?jobId={}", job.job_id);
        let logs = stage.get(&teams[0], &logs).await?;
        assert!(logs["entries"][0]["message"].is_string());

        stage.remove(&event).await?;
        assert_eq!(stage.simulator.statuses(), ["DELETE_COMPLETE"; 2]);
        Ok(())
    });
}

#[test]
fn a_participants_session_is_narrow_and_ends_with_the_event() {
    run(async {
        let stage = Stage::amazon().await?;
        let (event, teams) = stage.play(&[ID], &["red", "blue"]).await?;
        let job = stage.job(&teams[0], ID);
        let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
        let stack = unit["stackId"].as_str().unwrap();
        let ends = stage.platform.now.get() + HOUR / 2;
        let schedule = json!({ "endsAt": iso(ends) });
        stage
            .admin("PATCH", &format!("/events/{event}/schedule"), schedule)
            .await?;

        let path = access("cli-credentials", &job);
        let issued = stage.get(&teams[0], &path).await?["credentials"].take();
        assert_eq!(issued["awsAccountId"], COMPETITOR);
        assert_eq!(issued["region"], REGION);
        // The keys themselves last an hour; what they allow does not.
        assert_eq!(issued["expiration"], iso(ends));
        assert!(issued.get("simulator").is_none() && issued.get("endpointUrl").is_none());

        let calls = stage.simulator.take();
        let operations: Vec<&str> = calls.iter().map(|call| &*call.operation).collect();
        let looked = ["AssumeRole", "DescribeStackResource", "AssumeRole"];
        assert_eq!(operations, looked);
        assert_eq!(calls[0].field("RoleArn"), COMPETITOR_ROLE);
        let lookup = json!([{
            "Effect": "Allow",
            "Action": "cloudformation:DescribeStackResource",
            "Resource": stack,
        }]);
        assert_eq!(policy(&calls[0])["Statement"], lookup);
        assert_eq!(calls[2].field("ExternalId"), job.job_id);
        let denied = &policy(&calls[2])["Statement"][1];
        assert_eq!(denied["Effect"], "Deny");
        assert_eq!(
            denied["Condition"]["DateGreaterThanEquals"]["aws:CurrentTime"],
            iso(ends)
        );

        let path = access("console-signin-url", &job);
        let answer = stage.get(&teams[0], &path).await?;
        let login = url::Url::parse(answer["loginUrl"].as_str().unwrap()).unwrap();
        assert_eq!(login.host_str(), Some("signin.aws.amazon.com"));
        let query: std::collections::BTreeMap<_, _> = login.query_pairs().into_owned().collect();
        assert_eq!(query["Action"], "login");
        assert_eq!(query["SigninToken"], "sign-in-token");
        let console = format!("https://{REGION}.console.aws.amazon.com/");
        assert!(query["Destination"].starts_with(&console));
        let asked = stage.simulator.take().pop().unwrap();
        assert_eq!(asked.origin, "https://signin.aws.amazon.com");
        let session: Value = serde_json::from_str(asked.field("Session"))?;
        let viewer = unit["outputs"]["ParticipantViewerRoleArn"].as_str();
        assert_eq!(
            session["sessionId"],
            viewer.unwrap().replace('/', ".").as_str()
        );

        // The other team's environment, and everything after the end.
        let foreign = access("cli-credentials", &stage.job(&teams[1], ID));
        assert_eq!(refusal(stage.get(&teams[0], &foreign).await).0.0, 403);
        stage.advance(HOUR);
        assert_eq!(refusal(stage.get(&teams[0], &path).await).0.0, 409);
        assert!(stage.simulator.take().is_empty());
        Ok(())
    });
}

#[test]
fn only_the_viewer_role_of_the_teams_own_stack_is_assumed() {
    run(async {
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[ID], &["red", "blue"]).await?;
        let (job, other) = (stage.job(&teams[0], ID), stage.job(&teams[1], ID));
        let path = access("cli-credentials", &job);
        let other: Value = serde_json::from_str(other.unit.as_deref().unwrap())?;
        // A template or a damaged row names a role that the stack did not create.
        stage.edit_unit(&job, |unit| {
            unit["outputs"]["ParticipantViewerRoleArn"] =
                other["outputs"]["ParticipantViewerRoleArn"].clone();
        });
        assert_eq!(refusal(stage.get(&teams[0], &path).await).0.1, "not_ready");
        let looked = ["AssumeRole", "DescribeStackResource"];
        assert_eq!(stage.simulator.operations(), looked);
        for role in ["Admin", "TenkaCloud-CompetitorDeploy-Role"] {
            stage.edit_unit(&job, |unit| {
                let role = format!("arn:aws:iam::{COMPETITOR}:role/{role}");
                unit["outputs"]["ParticipantViewerRoleArn"] = role.into();
            });
            assert_eq!(refusal(stage.get(&teams[0], &path).await).0.0, 409);
        }
        stage.edit_unit(&job, |unit| unit["stackId"] = other["stackId"].clone());
        assert_eq!(refusal(stage.get(&teams[0], &path).await).0.0, 409);
        assert!(stage.simulator.take().is_empty());

        // A failed sign-in says nothing about the credentials it carried.
        stage.store.put_job(&job)?;
        stage.simulator.on(|call| {
            let asked = call.operation == "getSigninToken";
            let session = call.field("Session").to_owned();
            async move { asked.then(|| Err(Fault::internal(session))) }
        });
        let path = access("console-signin-url", &job);
        let ((status, kind), message) = refusal(stage.get(&teams[0], &path).await);
        assert_eq!((status, &*kind), (502, "federation_endpoint_failed"));
        assert!(!message.contains("role-secret"));
        let log = stage.platform.log.borrow().join("\n");
        assert!(!log.contains("role-secret") && !log.contains("operator-secret"));
        Ok(())
    });
}

#[test]
fn a_busy_or_silent_aws_is_asked_again() {
    run(async {
        let stage = Stage::amazon().await?;
        stage.account().await?;
        let (event, _) = stage.create(&[ID], &["red"]).await?;
        // Every operation is throttled at first, and the answer to the creation is lost.
        stage.simulator.creation.set(Creation::LosesResponse);
        let seen = std::cell::RefCell::new(std::collections::HashSet::new());
        stage.simulator.on(move |call| {
            let first = seen.borrow_mut().insert(call.operation.clone());
            async move { first.then(|| Ok(failure(400, "Throttling", "Rate exceeded"))) }
        });
        stage.simulator.take();
        stage.deploy(&event).await?;
        let created = stage.simulator.made("CreateStack");
        assert!(created.len() >= 2);
        let tokens: std::collections::HashSet<&str> = created
            .iter()
            .map(|call| call.field("ClientRequestToken"))
            .collect();
        assert_eq!(tokens.len(), 1);
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        assert_eq!(stage.simulator.exercises().len(), 1);

        // What AWS refuses for good is asked once.
        stage.simulator.heal();
        stage.simulator.take();
        stage.simulator.on(|call| {
            let refused = call.operation == "AssumeRole";
            async move { refused.then(|| Ok(failure(403, "AccessDenied", "No."))) }
        });
        let verify = format!("/admin/competitor-accounts/{COMPETITOR}/verify");
        assert_eq!(
            refusal(stage.admin("POST", &verify, Value::Null).await).0.0,
            422
        );
        assert_eq!(stage.simulator.operations(), ["AssumeRole"]);
        Ok(())
    });
}

#[test]
fn a_disruption_may_only_run_commands_on_its_own_server() {
    run(async {
        let stage = Stage::amazon().await?;
        let (event, teams) = stage.play(&[BATTLE], &["red", "blue"]).await?;
        let job = stage.job(&teams[0], BATTLE);
        let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
        let server = unit["outputs"]["InstanceId"].as_str().unwrap();
        let body = json!({
            "disruptionId": "frontend-down", "problemId": BATTLE, "scope": "team",
            "targetTeamIds": [teams[0].team_id], "requestId": "request-0001",
        });
        let fire = format!("/events/{event}/disruptions/fire");
        stage.admin("POST", &fire, body).await?;
        stage.host.disruption_tick().await?;
        let sent = stage.simulator.commands.borrow().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["InstanceIds"], json!([server]));
        let session = stage.simulator.made("AssumeRole").remove(0);
        assert_eq!(session.field("RoleArn"), COMPETITOR_ROLE);
        let allowed = &policy(&session)["Statement"][0];
        assert_eq!(allowed["Action"], "ssm:SendCommand");
        let resources = json!([
            format!("arn:aws:ec2:{REGION}:{COMPETITOR}:instance/{server}"),
            format!("arn:aws:ssm:{REGION}:{COMPETITOR}:document/AWS-RunShellScript"),
            format!("arn:aws:ssm:{REGION}::document/AWS-RunShellScript"),
        ]);
        assert_eq!(allowed["Resource"], resources);
        assert_eq!(
            stage.simulator.made("SendCommand")[0].origin,
            service("ssm")
        );
        Ok(())
    });
}

#[test]
fn stacks_of_a_simulator_are_never_looked_for_in_aws() {
    run(async {
        let stage = Stage::amazon().await?;
        let (event, teams) = stage.play(&[ID], &["red"]).await?;
        let job = stage.job(&teams[0], ID);
        let foreign = stage.edit_unit(&job, |unit| {
            unit["accountId"] = ACCOUNT.into();
            unit["roleArn"] = DEPLOY_ROLE.into();
        });
        stage.remove(&event).await?;
        let kept = stage.store.job(&foreign.job_id)?;
        assert_eq!(kept.status, JobStatus::Failed);
        assert!(kept.unit.is_some() && stage.simulator.take().is_empty());
        assert_eq!(
            stage.simulator.seed("unrelated", &[(JOB_TAG, "x")]).status,
            "CREATE_COMPLETE"
        );
        Ok(())
    });
}

#[test]
fn only_the_dedicated_users_own_key_is_accepted() {
    run(async {
        let refused = [
            (ACCOUNT, REGION, ACCESS_KEY),
            (OPERATOR, "us-gov-west-1", ACCESS_KEY),
            (OPERATOR, "evil.example/", ACCESS_KEY),
            (OPERATOR, REGION, "ASIAIOSFODNN7EXAMPLE"),
        ];
        for (account, region, key) in refused {
            fault(AmazonSettings::new(account, region, key, "secret").map(drop));
        }
        let platform = platform();
        let check = async |amazon: AmazonSettings, answer: Option<&str>| -> Result<()> {
            let aws = Simulator::amazon(platform.clone());
            if let Some(arn) = answer.map(str::to_owned) {
                aws.on(move |_| {
                    let identity = format!(
                        "<GetCallerIdentityResponse><GetCallerIdentityResult><Account>{OPERATOR}</Account><Arn>{arn}</Arn></GetCallerIdentityResult></GetCallerIdentityResponse>"
                    );
                    async move { Some(Ok(tenkacloud_https::message::Response::new(200, identity))) }
                });
            }
            amazon
                .check(aws as Rc<dyn Transport>, platform.clone())
                .await
        };
        check(amazon(), None).await?;
        let another = AmazonSettings::new(COMPETITOR, REGION, ACCESS_KEY, "secret")?;
        assert!(fault(check(another, None).await).contains(OPERATOR));
        for arn in [
            format!("arn:aws:iam::{OPERATOR}:root"),
            format!("arn:aws:iam::{OPERATOR}:user/admin"),
        ] {
            let message = fault(check(amazon(), Some(&arn)).await);
            assert!(
                message.contains("may only assume competitor roles"),
                "{message}"
            );
        }
        Ok(())
    });
}
