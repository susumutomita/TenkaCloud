//! A host whose exercises run in competitors' own AWS accounts.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::collections::BTreeSet;
use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{
    ACCESS_KEY, ACCOUNT, COMPETITOR, COMPETITOR_ROLE, Call, Creation, DEPLOY_ROLE, JOB_TAG,
    OPERATOR, REGION, Simulator, failure, parameters,
};
use support::{Entrant, Stage, amazon, fault, metadata, platform, refusal, run, snapshot};
use tenkacloud_cloud::{AmazonSettings, Features, StackOffer, stack_offer};
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::iso;
use tenkacloud_core::model::{Job, JobStatus, LeftOut};
use tenkacloud_https::message::Transport;

const ID: &str = "sample-parameter";
const BATTLE: &str = "sample-server";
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
        let ((status, kind), why) = refusal(stage.admin("POST", &verify, Value::Null).await);
        assert_eq!((status, &*kind), (422, "role_refused"));
        assert!(why.contains(COMPETITOR) && why.contains("TenkaCloud-CompetitorDeploy-Role"));
        *stage.simulator.roles.borrow_mut() = before;
        stage.simulator.take();
        stage.admin("POST", &verify, Value::Null).await?;
        let verified = stage.simulator.take();
        assert!(verified.iter().all(|call| call.origin == service("sts")));
        assert_eq!(verified[0].field("RoleArn"), COMPETITOR_ROLE);
        assert_eq!(verified[0].field("ExternalId"), external_id);
        assert_eq!(verified[0].caller, "operator");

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
        // The organizer follows it where AWS shows it.
        let path = format!("/events/{event}");
        let shown =
            stage.admin("GET", &path, Value::Null).await?.body["deploymentsByProblem"][ID].take();
        let shown = shown.as_array().unwrap().iter();
        let mut shown = shown.filter(|view| view["jobId"] == json!(job.job_id));
        let console = shown.next().unwrap()["console"].as_str().unwrap();
        let page = format!(
            "https://{REGION}.console.aws.amazon.com/cloudformation/home?region={REGION}#/stacks/events?stackId=arn%3Aaws%3A"
        );
        assert!(console.starts_with(&page), "{console}");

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
fn an_organizer_who_knows_the_risk_plays_in_the_hosts_own_account() {
    run(async {
        let stage = Stage::amazon_of(COMPETITOR).await?;
        let accounts = "/admin/competitor-accounts";
        for unaware in [
            json!({ "awsAccountId": COMPETITOR }),
            json!({ "awsAccountId": COMPETITOR, "hostingAccount": false }),
            json!({ "awsAccountId": COMPETITOR, "hostingAccount": "yes" }),
        ] {
            let refused = refusal(stage.admin("POST", accounts, unaware).await);
            assert_eq!(refused.0, (422, "hosting_account".to_owned()));
        }
        stage.account().await?;
        let listed = stage.admin("GET", accounts, Value::Null).await?.body;
        assert_eq!(listed["items"][0]["hostingAccount"], true);

        let (event, teams) = stage.create(&[ID], &["red"]).await?;
        stage.deploy(&event).await?;
        stage.begin(&event).await?;
        // The service itself deploys nothing: it goes through the role there as anywhere else.
        let created = stage.simulator.made("CreateStack");
        assert_eq!(created[0].caller, COMPETITOR_ROLE);
        assert_eq!(parameters(&created[0])["TenkaCloudAccountId"], COMPETITOR);
        let job = stage.job(&teams[0], ID);
        let issued = stage
            .get(&teams[0], &access("cli-credentials", &job))
            .await?;
        assert_eq!(issued["credentials"]["awsAccountId"], COMPETITOR);
        stage.remove(&event).await?;
        assert_eq!(stage.simulator.statuses(), ["DELETE_COMPLETE"]);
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

        // A page that the environment names opens with the same session, and nothing else does.
        let parameter = format!("{console}systems-manager/parameters/tc-x/hello/description");
        stage.edit_unit(&job, |unit| {
            unit["outputs"]["ParameterConsoleUrl"] = parameter.clone().into();
            unit["outputs"]["Elsewhere"] = "https://console.aws.amazon.com.example/".into();
        });
        let page = |name: &str| format!("{path}&output={name}");
        let answer = stage.get(&teams[0], &page("ParameterConsoleUrl")).await?;
        let login = url::Url::parse(answer["loginUrl"].as_str().unwrap()).unwrap();
        assert!(
            login
                .query_pairs()
                .any(|it| it == ("Destination".into(), parameter.as_str().into()))
        );
        stage.simulator.take();
        for name in ["Elsewhere", "ParameterName", "Unknown"] {
            let refused = refusal(stage.get(&teams[0], &page(name)).await);
            assert_eq!(refused.0, (400, "invalid_output".to_owned()));
        }
        let cli = access("cli-credentials", &job) + "&output=ParameterConsoleUrl";
        assert_eq!(refusal(stage.get(&teams[0], &cli).await).0.0, 400);
        assert!(stage.simulator.take().is_empty());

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
        stage.disrupt().await?;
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

#[test]
fn a_stack_pins_just_the_selected_note_in_each_language() {
    run(async {
        // Keep the sample edition and its saved-event projections unchanged.
        let owned = tempfile::tempdir().unwrap();
        let mut source = snapshot();
        source.directory = owned.path().to_owned();
        source.problem_root = source.directory.clone();
        let sample = "battles/sample-server";
        let path = source.directory.join(sample);
        std::fs::create_dir_all(&path).unwrap();
        let mut original = metadata(sample);
        original["environmentInstructions"] =
            json!({"simulator":"見本のローカル画面です。","aws":"見本の AWS 画面です。"});
        original["i18n"]["en"]["environmentInstructions"] =
            json!({"simulator":"Sample local screen.","aws":"Sample AWS screen."});
        std::fs::write(path.join("metadata.json"), original.to_string()).unwrap();
        std::fs::write(path.join("template.yaml"), support::template(sample)).unwrap();
        for (stage, key) in [
            (Stage::amazon().await?, "aws"),
            (Stage::battle().await?, "simulator"),
        ] {
            let offer = stack_offer(std::slice::from_ref(&source), stage.hosting.features())?;
            let sample = offer
                .problems
                .iter()
                .find(|p| p.problem_id == BATTLE)
                .unwrap();
            let definition = &sample.definition;
            let english = definition.member("english")?;
            for (text, source) in [
                (definition.member("instructions")?, &original),
                (&english["instructions"], &original["i18n"]["en"]),
            ] {
                let common = source["instructions"].as_str().unwrap();
                let note = source["environmentInstructions"][key].as_str().unwrap();
                assert_eq!(text.as_str().unwrap(), format!("{common}\n\n{note}"));
            }
            assert!(english.get("environmentInstructions").is_none());
            assert!(definition.member("environmentInstructions")?.is_null());
        }
        Ok(())
    });
}

#[test]
fn every_problem_that_can_be_scored_is_offered() {
    run(async {
        let stage = Stage::amazon().await?;
        let catalog = stage.engine.catalog();
        let mut offered: Vec<&str> = catalog.iter().map(|each| &*each.problem_id).collect();
        offered.sort_unstable();
        assert_eq!(
            offered,
            [
                "intrusion-watch",
                "sample-attacks",
                "sample-board",
                "sample-function",
                "sample-page",
                "sample-parameter",
                "sample-phases",
                "sample-questions",
                "sample-server",
            ]
        );
        // What stays out is said, with its reason.
        let offer = stack_offer(&[snapshot()], stage.hosting.features())?;
        let left_out = |id: &str, lacks: &str, reason: &str| LeftOut {
            problem_id: id.into(),
            name: None,
            english_name: None,
            lacks: lacks.into(),
            reason: reason.into(),
        };
        let reason =
            "it also deploys to clouds that this host does not operate: gcp, azure, sakura";
        let expected = [left_out("sample-clouds", "clouds", reason)];
        assert_eq!(offer.left_out, expected);
        // A Simulator says what it can create, and AWS answers for the rest.
        let simulated = Stage::battle().await?;
        let offer = stack_offer(&[snapshot()], simulated.hosting.features())?;
        let offered: Vec<&str> = offer
            .problems
            .iter()
            .map(|each| &*each.problem_id)
            .collect();
        let expected = [
            "sample-function",
            "sample-page",
            "sample-parameter",
            "sample-server",
        ];
        assert_eq!(offered, expected);
        for (id, lacks, reason) in [
            (
                "sample-questions",
                "amazon",
                "the Simulator cannot create AWS::WAFv2::WebACL",
            ),
            (
                "sample-attacks",
                "amazon",
                "only AWS can answer for its scoring (uptime-multi)",
            ),
            (
                "intrusion-watch",
                "amazon",
                "only AWS can answer for its scoring (attack-detection)",
            ),
            (
                "sample-clouds",
                "clouds",
                "it needs other clouds, which a shared service can use (tenkacloud cloud)",
            ),
        ] {
            let expected = left_out(id, lacks, reason);
            assert!(offer.left_out.contains(&expected), "{:#?}", offer.left_out);
        }
        // Without virtual machines, its Battle about a server stays out as well.
        let reason = |offer: &StackOffer, id: &str| {
            let found = offer
                .left_out
                .iter()
                .find(|it| it.problem_id == id)
                .unwrap();
            (found.lacks.clone(), found.reason.clone())
        };
        let features = Features {
            machines: false,
            ..simulated.hosting.features().clone()
        };
        let without = stack_offer(&[snapshot()], &features)?;
        let (lacks, says) = reason(&without, "sample-server");
        assert!(lacks == "machine" && says.contains("--battle-bundle"));
        // A host without any Simulator names the same problems, and says what it lacks.
        let none = stack_offer(&[snapshot()], &Features::default())?;
        let known = offer.problems.len() + offer.left_out.len();
        assert_eq!((none.problems.len(), none.left_out.len()), (0, known));
        for id in expected {
            let (lacks, says) = reason(&none, id);
            assert!(lacks == "amazon" && says.contains("neither AWS nor a Simulator"));
        }
        // The organizer's list shows them, without what only their author may read.
        for problem in &offer.problems {
            let shown = problem.organizer_metadata.as_ref().unwrap();
            assert!(shown["shortDescription"].is_string() && shown.get("cfnTemplate").is_none());
        }
        Ok(())
    });
}

#[test]
fn every_problem_can_be_deployed_for_a_team_with_the_longest_name() {
    run(async {
        let stage = Stage::amazon().await?;
        let catalog = stage.engine.catalog();
        let problems: Vec<&str> = catalog.iter().map(|each| &*each.problem_id).collect();
        let slug = "the-team-with-the-longest-name-of-all-40";
        assert_eq!(slug.len(), 40);
        stage.account().await?;
        // The same team in the same account, at two events.
        let mut names = BTreeSet::new();
        for _ in 0..2 {
            let (event, _) = stage.create(&problems, &[slug]).await?;
            stage.deploy(&event).await?;
            for job in stage.jobs(&event) {
                assert_eq!(job.status.as_str(), "COMPLETE", "{:?}", job.error);
                let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
                names.insert(unit["stackName"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(names.len(), 2 * problems.len());
        for name in names {
            // What the templates demand of a prefix.
            let word = |word: &str| {
                let known = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
                !word.is_empty() && word.bytes().all(known)
            };
            assert!(
                name.starts_with("tc-") && name.split('-').all(word),
                "{name}"
            );
        }
        Ok(())
    });
}

/// Scores the next minute.
async fn minute(stage: &Stage) -> Result<()> {
    stage.advance(60_000);
    stage.host.uptime_tick().await
}

async fn register(stage: &Stage, team: &Entrant, path: &str, url: &str) -> Result<Value> {
    let path = format!("/portal/me/problems/{path}");
    stage.post(team, &path, json!({ "url": url })).await
}

#[test]
fn a_stack_that_counts_attacks_earns_points_for_each_of_them() {
    run(async {
        const WATCH: &str = "intrusion-watch";
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[WATCH], &["red", "blue"]).await?;
        let stacks = stage.simulator.exercises();
        let count = |team: &Entrant, count: &str| {
            let job = stage.job(team, WATCH);
            let own = |stack: &&support::simulator::Stack| {
                stack.tags.iter().any(|(_, value)| *value == job.job_id)
            };
            let name = &stacks.iter().find(own).unwrap().name;
            let parameter = (format!("/{name}/attacks"), count.to_owned());
            stage.simulator.parameters.borrow_mut().extend([parameter]);
        };
        let scores = async || {
            minute(&stage).await?;
            let scores = teams.iter().map(|team| stage.team(team).score.0);
            let scores: Vec<f64> = scores.collect();
            Ok::<_, Fault>(scores)
        };
        // Where the count stood before the first look earns nothing.
        count(&teams[0], "7");
        assert_eq!(scores().await?, [0.0, 0.0]);
        let me = stage.get(&teams[0], "/portal/me").await?;
        let shown = json!({ "kind": "attack-detection", "pointsPerAttack": 5 });
        assert_eq!(me["problems"][0]["scoring"], shown);
        assert_eq!(me["problems"][0]["applicationStatus"]["overall"], "healthy");
        let other = stage.get(&teams[1], "/portal/me").await?;
        assert_eq!(other["problems"][0]["applicationStatus"]["overall"], "down");

        count(&teams[0], "10");
        count(&teams[1], "3");
        assert_eq!(scores().await?, [15.0, 0.0]);
        // It neither pays twice nor for a counter that started over, and never too much at once.
        assert_eq!(scores().await?, [15.0, 0.0]);
        count(&teams[0], "1");
        count(&teams[1], "many");
        assert_eq!(scores().await?, [15.0, 0.0]);
        count(&teams[0], "1000000");
        count(&teams[1], "4");
        assert_eq!(scores().await?, [515.0, 5.0]);

        // A count that cannot be asked for is not a count of zero.
        stage.simulator.fail("GetParameter");
        assert_eq!(scores().await?, [515.0, 5.0]);
        stage.simulator.heal();
        count(&teams[1], "6");
        assert_eq!(scores().await?, [515.0, 15.0]);
        Ok(())
    });
}

#[test]
fn a_problem_may_offer_the_address_of_the_own_server() {
    run(async {
        const BOARD: &str = "sample-board";
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[BOARD], &["red", "blue"]).await?;
        let red = &teams[0];
        let path = format!("/portal/me/problems/{BOARD}/endpoints");
        let job = stage.job(red, BOARD);
        let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
        let host = unit["outputs"]["BaseUrlHint"].as_str().unwrap();
        let slots = stage.get(red, &path).await?["endpoints"].clone();
        for (index, slot) in ["first", "second"].into_iter().enumerate() {
            assert_eq!(slots[index]["scoringTarget"], format!("{host}/{slot}"));
            // An offer scores nothing before the team takes it.
            assert!(slots[index].get("effectiveUrl").is_none());
        }
        minute(&stage).await?;
        assert!(stage.internet.probed.take().is_empty());
        let offered = slots[0]["scoringTarget"].as_str().unwrap();
        let taken = register(&stage, red, &format!("{BOARD}/endpoints/first"), offered).await?;
        assert_eq!(taken["endpoints"][0]["effectiveUrl"], offered);
        Ok(())
    });
}

#[test]
fn a_defended_service_loses_points_until_the_attacks_fail() {
    run(async {
        const DEFENCE: &str = "sample-attacks";
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[DEFENCE], &["red", "blue"]).await?;
        let red = &teams[0];
        // Nobody is asked, and nobody scores, before anything is registered.
        minute(&stage).await?;
        assert!(stage.internet.probed.take().is_empty());

        // Where scoring reaches no addresses, one is refused at once and not found down later.
        let address = async || {
            let path = format!("{DEFENCE}/endpoints/frontend");
            register(&stage, red, &path, "http://198.51.99.7").await
        };
        stage.internet.by_name_only.set(true);
        let refused = (422, "host_name_required".to_owned());
        assert_eq!(refusal(address().await).0, refused);
        stage.internet.by_name_only.set(false);
        address().await?;

        let (web, api) = ("https://red.example", "http://api.red.example:8080");
        let slots = register(&stage, red, &format!("{DEFENCE}/endpoints/frontend"), web).await?;
        assert_eq!(slots["endpoints"][0]["effectiveUrl"], web);
        // Where the team's server listens is for the team to find out.
        assert!(slots["endpoints"][0].get("scoringTarget").is_none());
        register(&stage, red, &format!("{DEFENCE}/endpoints/api"), api).await?;
        stage.internet.answer("https://red.example/", 200, "");
        let status = "http://api.red.example:8080/status";
        let login = "http://api.red.example:8080/login";
        stage.internet.answer(status, 200, "{}");
        stage.internet.answer(login, 200, "{}");
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 60.0);

        let view = stage.get(red, "/portal/me").await?;
        let problem = &view["problems"][0];
        assert_eq!(
            problem["scoring"],
            json!({ "kind": "uptime-multi", "pointsAllOk": 100 })
        );
        assert_eq!(problem["applicationStatus"]["overall"], "healthy");
        assert_eq!(problem["lastResult"], "ok");
        let probes = &problem["attackProbeStatus"]["probes"];
        assert_eq!(probes[1], json!({ "penalty": 20, "outcome": "landed" }));
        assert!(!view.to_string().contains("/login"));

        stage.internet.answer(login, 401, "{}");
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 160.0);
        stage.internet.answer(status, 500, "");
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 160.0);

        // The marks of attacks are listed by themselves, not among the scores.
        let job = stage.job(red, DEFENCE);
        let attacks = format!("/portal/me/battle-attacks?jobId={}", job.job_id);
        let attacks = stage.get(red, &attacks).await?;
        assert_eq!(attacks["problemId"], DEFENCE);
        let events = attacks["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert!(events[0]["recoveredAt"].is_null() && events[1]["recoveredAt"].is_string());
        let scores = stage.get(red, "/portal/me/score-events").await?;
        assert_eq!(scores["entries"].as_array().unwrap().len(), 2);
        let foreign = format!("/portal/me/battle-attacks?jobId={}", job.job_id);
        let refused = stage.get(&teams[1], &foreign).await;
        assert_eq!(refusal(refused).0, (404, "not_found".to_owned()));
        assert_eq!(stage.team(&teams[1]).score.0, 0.0);
        Ok(())
    });
}

#[test]
fn a_production_ready_service_earns_its_bonus_once() {
    run(async {
        const APP: &str = "sample-phases";
        let stage = Stage::amazon().await?;
        let (event, teams) = stage.play(&[APP], &["red"]).await?;
        let red = &teams[0];
        let base = "http://app.red.example";
        register(&stage, red, &format!("{APP}/endpoints/app"), base).await?;
        let describe = |platform: &str| {
            let body = json!({ "platform": platform, "posture": { "waf": true } }).to_string();
            for path in ["meta", "posture"] {
                stage.internet.answer(&format!("{base}/{path}"), 200, &body);
            }
        };
        describe("start");
        stage.internet.answer(&format!("{base}/score"), 200, "");
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 100.0);
        let view = stage.get(red, "/portal/me").await?;
        let problem = &view["problems"][0];
        let scoring = json!({ "kind": "phased-polling", "pointsPerSuccess": 800 });
        assert_eq!(problem["scoring"], scoring);
        assert_eq!(problem["posture"], json!({ "waf": true }));
        assert_eq!(problem["platform"], "start");

        describe("production");
        minute(&stage).await?;
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 100.0 + 600.0 + 30_000.0 + 600.0);
        // The last phase asks for the score somewhere else.
        stage.advance(80 * 60_000);
        stage.internet.probed.take();
        minute(&stage).await?;
        assert_eq!(stage.team(red).score.0, 31_300.0 - 100.0);
        let probed = stage.internet.probed.take();
        assert!(probed.contains(&format!("{base}/score?incident=true")));

        // Divisions compare how teams recover one and the same server.
        let divided = json!({
            "name": "Divided", "problems": [{ "problemId": APP }],
            "divisions": { "agentModel": "m", "agentBudget": "b" },
            "teams": [{ "internalSlug": "red", "awsAccountId": COMPETITOR, "division": "human" }],
        });
        let refused = stage.admin("POST", "/events", divided).await;
        assert_eq!(refusal(refused).0.0, 422);
        stage.remove(&event).await
    });
}

#[test]
fn a_battle_counts_its_time_from_the_start_of_the_event() {
    run(async {
        const APP: &str = "sample-phases";
        let stage = Stage::amazon().await?;
        stage.account().await?;
        let (event, teams) = stage.create(&[APP], &["red"]).await?;
        // The environments were ready hours before.
        stage.deploy(&event).await?;
        stage.advance(5 * 60 * 60_000);
        stage.begin(&event).await?;
        let base = "http://app.red.example";
        register(&stage, &teams[0], &format!("{APP}/endpoints/app"), base).await?;
        let asked = async |path: &str| -> Result<bool> {
            stage.internet.probed.take();
            minute(&stage).await?;
            Ok(stage
                .internet
                .probed
                .take()
                .contains(&format!("{base}/{path}")))
        };
        assert!(asked("score").await?);
        stage.advance(80 * 60_000);
        assert!(asked("score?incident=true").await?);
        Ok(())
    });
}

#[test]
fn each_answer_of_a_problem_is_found_and_scored_by_itself() {
    run(async {
        const RESPONSE: &str = "sample-questions";
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[RESPONSE], &["red", "blue"]).await?;
        let red = &teams[0];
        let submit = async |flag: &str, id: Option<&str>| {
            let mut body = json!({ "problemId": RESPONSE, "flag": flag });
            if let Some(id) = id {
                body["flagId"] = id.into();
            }
            stage.post(red, "/portal/me/submit-flag", body).await
        };
        let job = stage.job(red, RESPONSE);
        let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
        let answer = |key: &str| unit["outputs"][key].as_str().unwrap().to_owned();
        let flags = metadata(&format!("challenges/{RESPONSE}"))["scoring"]["flags"].take();
        let flags = flags.as_array().unwrap();

        for id in [None, Some("nothing")] {
            let refused = refusal(submit("x", id).await).0;
            assert_eq!(refused, (404, "unknown_flag".to_owned()));
        }
        let first = flags[0]["id"].as_str().unwrap();
        // The answer to another question is no answer to this one.
        let other = answer(flags[1]["flagOutputKey"].as_str().unwrap());
        let wrong = json!({ "kind": "wrong", "scoreDelta": -3, "wrongCount": 1, "totalScore": -3 });
        assert_eq!(submit(&other, Some(first)).await?, wrong);
        let hint = format!("/portal/me/problems/{RESPONSE}/hints/{first}-1/reveal");
        assert_eq!(stage.post(red, &hint, json!({})).await?["kind"], "ok");

        for (index, flag) in flags.iter().enumerate() {
            let id = flag["id"].as_str().unwrap();
            let right = answer(flag["flagOutputKey"].as_str().unwrap());
            let view = stage.get(red, "/portal/me").await?;
            let problem = &view["problems"][0];
            assert_eq!(problem["scoring"]["flags"][index]["solved"], false);
            assert!(problem.get("writeup").is_none());
            assert_eq!(stage.team(red).completed_problems, 0);
            let accepted = submit(&right, Some(id)).await?;
            assert_eq!(
                (&accepted["kind"], &accepted["flagId"]),
                (&json!("ok"), &json!(id))
            );
            assert_eq!(submit(&right, Some(id)).await?["kind"], "already_scored");
        }
        assert_eq!(stage.team(red).completed_problems, 1);
        let view = stage.get(red, "/portal/me").await?;
        let problem = &view["problems"][0];
        assert_eq!(problem["scoring"]["points"], 300);
        assert!(problem["writeup"].is_string() && problem["i18n"]["en"]["writeup"].is_string());
        let outputs = problem["stackOutputs"].as_object().unwrap();
        assert!(outputs.contains_key("BriefingParameterName"));
        assert!(!view.to_string().contains("TC{"));

        // The other team sees the points, not which answers they were for.
        let board = stage
            .get(&teams[1], "/portal/leaderboard/score-events")
            .await?;
        assert!(!board.to_string().contains(first));
        let board = stage.get(&teams[1], "/portal/leaderboard").await?;
        assert_eq!(board["entries"][0]["completedProblems"], 1);
        Ok(())
    });
}

#[test]
fn force_archive_keeps_the_failed_stack_in_the_organizer_view() {
    run(async {
        for (stage, simulated) in [
            (Stage::plain().await?, true),
            (Stage::amazon().await?, false),
        ] {
            let (event, teams) = stage.play(&[ID], &["red"]).await?;
            let path = format!("/events/{event}");
            let archive = format!("{path}/archive");
            let force = json!({"force":true});
            assert_eq!(
                refusal(stage.admin("POST", &archive, force.clone()).await)
                    .0
                    .0,
                409
            );
            stage.simulator.on(|call| {
                let refused = call.operation == "DeleteStack";
                async move { refused.then(|| Ok(failure(403, "AccessDenied", "No."))) }
            });
            stage.remove(&event).await?;
            let before = stage.admin("GET", &path, Value::Null).await?.body;
            assert_eq!(before["teardownStatus"], "incomplete");
            let retained = stage.job(&teams[0], ID).unit.unwrap();
            let unit: Value = serde_json::from_str(&retained)?;
            for body in [json!({}), json!({"force":false})] {
                let refused = refusal(stage.admin("POST", &archive, body).await);
                assert_eq!(refused.0, (409, "environments_remain".to_owned()));
            }
            assert_eq!(
                refusal(stage.admin("POST", &archive, json!({"force":"true"})).await)
                    .0
                    .0,
                400
            );
            stage.simulator.take();
            stage.admin("POST", &archive, force).await?;
            assert!(stage.simulator.take().is_empty());
            let stage = stage.restart().await?;
            let after = stage.admin("GET", &path, Value::Null).await?.body;
            assert_eq!(after["teardownStatus"], "incomplete");
            assert_eq!(
                after["deploymentsByProblem"][ID][0]["retainedEnvironment"],
                true
            );
            assert_eq!(after["cloudChargesPossible"], !simulated);
            assert_eq!(after["status"], "ARCHIVED");
            assert_eq!(
                before["deploymentsByProblem"],
                after["deploymentsByProblem"]
            );
            let job = &after["deploymentsByProblem"][ID][0];
            assert_eq!(
                job["remainingStack"],
                json!({
                    "accountId": unit["accountId"], "id": unit["stackId"], "region": REGION,
                    "name": unit["stackName"], "simulator": simulated,
                })
            );
            assert_eq!(job["console"].is_string(), !simulated);
            assert_eq!(stage.job(&teams[0], ID).unit, Some(retained));
        }
        Ok(())
    });
}

#[test]
fn pinned_composite_charges_follow_the_providers_and_team_bindings() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let (event, _) = stage.create(&[ID], &["red", "blue"]).await?;
        let path = format!("/events/{event}");
        let mut pinned = stage.store.event(&event)?;
        // Synthetic catalog snapshots. No targets are deployed.
        let target = |provider: &str| json!({"id":provider,"provider":provider,"engine":"example","body":{}});
        for (targets, expected) in [
            (vec![target("aws"), target("gcp")], true),
            (vec![target("aws")], false),
        ] {
            let problem = &mut pinned.problems[0];
            problem.runtime = Some(tenkacloud_core::model::Runtime::Cloud);
            problem.definition = json!({"kind":"cloud","targets":targets}).to_string().into();
            stage.store.put_event(&pinned)?;
            let detail = stage.admin("GET", &path, Value::Null).await?.body;
            assert_eq!(detail["cloudChargesPossible"], expected);
        }
        let mut team = stage.store.teams(&event)?.remove(0);
        team.aws = None;
        stage.store.put_team(&team)?;
        let detail = stage.admin("GET", &path, Value::Null).await?.body;
        assert!(detail.get("cloudChargesPossible").is_none());
        Ok(())
    });
}
