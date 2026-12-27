//! Problems in clouds other than AWS, and in several at once.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::RefCell;

use serde_json::{Value, json};
use support::clouds::{GOOGLE, State, connection, snapshot};
use support::simulator::{COMPETITOR, OPERATOR, parameters};
use support::{Entrant, Stage, refusal, run};
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Job, JobStatus};

const SAMPLE: &str = "sample-clouds";
const ALL: [&str; 3] = ["gcp", "azure", "sakura"];

async fn connect(stage: &Stage, slug: &str, providers: &[&str]) -> Result<()> {
    for provider in providers {
        let path = format!("/admin/team-cloud-credentials/{provider}/{slug}");
        stage.admin("PUT", &path, connection(provider)).await?;
    }
    Ok(())
}

/// A deployed and started event of one team.
async fn play(stage: &Stage, problem: &str, providers: &[&str]) -> Result<(String, Entrant)> {
    stage.account().await?;
    connect(stage, "red", providers).await?;
    let (event, mut teams) = stage.create(&[problem], &["red"]).await?;
    stage.deploy(&event).await?;
    stage.begin(&event).await?;
    Ok((event, teams.remove(0)))
}

/// How the organizer sees the only environment.
async fn detail(stage: &Stage, event: &str) -> Result<Value> {
    let path = format!("/events/{event}");
    let event = stage.admin("GET", &path, Value::Null).await?.body;
    let deployments = event["deploymentsByProblem"].as_object().unwrap();
    Ok(deployments.values().next().unwrap()[0].clone())
}

fn target<'a>(view: &'a Value, id: &str) -> &'a Value {
    let targets = view["targets"].as_array().unwrap();
    targets.iter().find(|it| it["targetId"] == id).unwrap()
}

/// What the next minute earns.
async fn minute(stage: &Stage, team: &Entrant) -> Result<f64> {
    let before = stage.team(team).score.0;
    stage.advance(60_000);
    stage.host.uptime_tick().await?;
    Ok(stage.team(team).score.0 - before)
}

fn hello(provider: &str) -> &'static str {
    match provider {
        "aws" => "https://hello.aws.example/",
        "gcp" => "https://hello.gcp.example/",
        "azure" => "https://hello.azure.example/healthz",
        _ => "https://hello.sakura.example/healthz",
    }
}

#[test]
fn one_problem_runs_in_four_clouds_at_once() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        let catalog = stage.admin("GET", "/host/catalog", Value::Null).await?.body;
        let items = catalog["items"].as_array().unwrap();
        let item = items.iter().find(|it| it["problemId"] == SAMPLE).unwrap();
        assert_eq!(item["providers"], json!(["aws", "gcp", "azure", "sakura"]));

        let (event, team) = play(&stage, SAMPLE, &ALL).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        let job = stage.job(&team, SAMPLE);
        for provider in ALL {
            let made = clouds.deployment(provider);
            assert!(made.name.len() <= 63, "{}", made.name);
            assert!(made.name.starts_with("tc-"), "{}", made.name);
            assert_eq!(clouds.count(provider), 1);
        }

        // Each template gets the same three values by names of its own.
        let google = clouds.deployment("gcp");
        let blueprint = &google.body["terraformBlueprint"];
        let input = &blueprint["inputValues"];
        assert_eq!(input["tenkacloud_name_prefix"]["inputValue"], google.name);
        assert_eq!(input["tenkacloud_problem_id"]["inputValue"], SAMPLE);
        assert_eq!(input["tenkacloud_team"]["inputValue"], "red");
        let (object, module) = clouds.bucket.borrow().clone().pop_first().unwrap();
        assert!(module.starts_with(b"PK"));
        assert!(object.starts_with("tenkacloud/acme/red/sample-clouds/"));
        let source = format!("gs://red-bucket/{object}#77");
        assert_eq!(blueprint["gcsSource"], source);
        let azure = clouds.deployment("azure");
        let parameters = &azure.body["properties"]["parameters"];
        assert_eq!(parameters["tenkacloudNamePrefix"]["value"], azure.name);
        assert_eq!(azure.body["location"], "japaneast");
        assert_eq!(azure.body["tags"]["tenkacloud-job"], job.job_id);
        let sakura = clouds.deployment("sakura");
        assert_eq!(sakura.body["name"], sakura.name);
        let env = sakura.body["components"][0]["env"].as_array().unwrap();
        // The author's own values stay, except where they would pass for the host's.
        assert_eq!(env[0], json!({ "key": "GREETING", "value": "hi" }));
        assert!(env.contains(&json!({ "key": "TENKACLOUD_TEAM", "value": "red" })));
        assert_eq!(env.len(), 4);

        let shown = detail(&stage, &event).await?;
        let composite = &shown["composite"];
        assert_eq!(composite["targets"].as_array().unwrap().len(), 4);
        assert_eq!(target(composite, "gcp-hello")["status"], "COMPLETE");
        assert_eq!(
            target(composite, "aws-hello")["dependencyState"],
            "complete"
        );

        let me = stage.get(&team, "/portal/me").await?;
        let problem = &me["problems"][0];
        assert_eq!(problem["provider"], "composite");
        assert_eq!(problem["awsAccountId"], COMPETITOR);
        let outputs = &problem["stackOutputs"];
        assert_eq!(
            outputs["gcp-hello: GcpHelloUrl"],
            "https://hello.gcp.example/"
        );
        assert_eq!(
            outputs["sakura-hello: BaseUrl"],
            "https://hello.sakura.example"
        );
        assert_eq!(
            outputs["aws-hello: AwsHelloUrl"],
            "https://hello.aws.example/"
        );
        // Google Cloud called this one a secret, so nobody keeps it.
        assert!(!me.to_string().contains("gcp-admin"));
        assert!(!job.unit.as_deref().unwrap().contains("gcp-admin"));

        // Only the target in AWS has a console that this host opens.
        let aws = target(problem, "aws-hello")["targetDeploymentId"].as_str();
        let page = |id: &str| {
            format!(
                "/portal/me/composite/{}/targets/{id}/cli-credentials",
                job.job_id
            )
        };
        let session = stage.get(&team, &page(aws.unwrap())).await?;
        assert!(session.to_string().contains("role-token"));
        let azure = target(problem, "azure-hello")["targetDeploymentId"].as_str();
        let other = stage.get(&team, &page(azure.unwrap())).await?;
        assert_eq!(other["error"], "capability_mismatch");
        assert_eq!(other["provider"], "azure");

        for provider in ["aws", "gcp", "azure"] {
            stage.internet.answer(hello(provider), 200, "");
        }
        assert_eq!(minute(&stage, &team).await?, 0.0);
        stage.internet.answer(hello("sakura"), 200, "");
        assert_eq!(minute(&stage, &team).await?, 100.0);
        stage.internet.answer(hello("azure"), 503, "");
        assert_eq!(minute(&stage, &team).await?, 0.0);

        let used = "/admin/team-cloud-credentials/azure/red";
        let refused = stage.admin("DELETE", used, Value::Null).await;
        assert_eq!(refusal(refused).0, (409, "team_credential_in_use".into()));
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED"]);
        assert!(clouds.is_empty());
        assert_eq!(stage.simulator.statuses(), ["DELETE_COMPLETE"]);
        stage.admin("DELETE", used, Value::Null).await?;
        Ok(())
    });
}

/// CloudFormation refuses a stack that is given what its template does not declare.
#[test]
fn a_stack_among_other_targets_is_given_only_what_it_takes() {
    run(async {
        let stage = Stage::everywhere().await?;
        let (event, _) = play(&stage, "hub", &["azure"]).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        let made = stage.simulator.made("CreateStack");
        let given = parameters(made.last().unwrap());
        assert_eq!(given.keys().collect::<Vec<_>>(), ["NamePrefix"]);
        assert_eq!(given["NamePrefix"], made.last().unwrap().field("StackName"));
        Ok(())
    });
}

#[test]
fn a_target_waits_for_those_it_depends_on() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure", "sakura"]).await?;
        let (event, teams) = stage.create(&["relay"], &["red"]).await?;

        clouds.fails.set("azure");
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        assert_eq!(clouds.count("sakura"), 0);
        let shown = detail(&stage, &event).await?;
        let back = target(&shown["composite"], "back");
        assert_eq!(back["status"], "FAILED");
        let why = back["failureReason"].as_str().unwrap();
        assert!(why.ends_with("QuotaExceeded: No cores are left."), "{why}");
        let front = target(&shown["composite"], "front");
        assert_eq!(front["status"], "PENDING");
        assert_eq!(front["dependencyState"], "blocked");

        // A retry clears away what the failed attempt left.
        clouds.fails.set("");
        stage.retry(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        assert_eq!(clouds.count("azure"), 1);
        assert_eq!(clouds.requests("DELETE", "deploymentStacks").len(), 1);
        let env = clouds.deployment("sakura").body["components"][0]["env"].clone();
        let upstream = json!({ "key": "UPSTREAM", "value": "https://hello.azure.example" });
        assert!(env.as_array().unwrap().contains(&upstream));

        stage.begin(&event).await?;
        let me = stage.get(&teams[0], "/portal/me").await?;
        // Nothing of it needs an AWS account.
        assert!(me["problems"][0].get("awsAccountId").is_none());
        for provider in ["azure", "sakura"] {
            let url = hello(provider).trim_end_matches("/healthz");
            stage.internet.answer(url, 200, "");
        }
        assert_eq!(minute(&stage, &teams[0]).await?, 30.0);
        stage.remove(&event).await?;
        assert!(clouds.is_empty());
        Ok(())
    });
}

#[test]
fn a_flag_in_azure_is_scored_and_never_shown() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure"]).await?;
        let (event, teams) = stage.create(&["hello-azure"], &["red"]).await?;
        stage.deploy(&event).await?;
        stage.begin(&event).await?;
        let team = &teams[0];
        let me = stage.get(team, "/portal/me").await?;
        let problem = &me["problems"][0];
        assert_eq!(problem["provider"], "azure");
        assert_eq!(problem["accessCapabilities"], json!(["external-portal"]));
        assert_eq!(problem["stackOutputs"]["Replicas"], "2");
        assert!(!me.to_string().contains("TC{"), "{me:#}");
        assert!(!detail(&stage, &event).await?.to_string().contains("TC{"));
        assert!(!format!("{:?}", stage.jobs(&event)).contains("azure secret&"));

        let flag = format!("TC{{{}}}", clouds.deployment("azure").name);
        let submit = async |flag: &str| {
            let body = json!({ "problemId": "hello-azure", "flag": flag });
            stage.post(team, "/portal/me/submit-flag", body).await
        };
        assert_eq!(submit("TC{guess}").await?["kind"], "wrong");
        assert_eq!(submit(&flag).await?["kind"], "ok");
        assert_eq!(stage.team(team).score.0, 95.0);
        Ok(())
    });
}

#[test]
fn a_team_without_a_connection_cannot_enter() {
    run(async {
        let stage = Stage::everywhere().await?;
        connect(&stage, "red", &["azure"]).await?;
        let refused = stage.create(&["relay"], &["red"]).await;
        assert_eq!(refusal(refused.map(|_| ())).0.0, 422);
        // Where Terraform modules go is asked for only by Google Cloud.
        let path = "/admin/team-cloud-credentials/gcp/red";
        let mut bare = connection("gcp");
        bare.as_object_mut().unwrap().remove("artifactBucket");
        stage.admin("PUT", path, bare).await?;
        connect(&stage, "red", &["sakura"]).await?;
        let refused = stage.create(&[SAMPLE], &["red"]).await;
        assert_eq!(refusal(refused.map(|_| ())).0.0, 422);
        let status = stage.admin("GET", path, Value::Null).await?.body;
        assert_eq!(status["registered"], true);
        assert!(!status.to_string().contains("red-project"));
        Ok(())
    });
}

/// The environment as a host left it that ended while `target` was being made.
fn interrupted(stage: &Stage, job: &Job, target: usize) -> Job {
    let job = Job {
        status: JobStatus::InProgress,
        ..job.clone()
    };
    stage.edit_unit(&job, |unit| {
        let unit = &mut unit["targets"][target];
        unit["status"] = "IN_PROGRESS".into();
        unit.as_object_mut().unwrap().remove("outputs");
    })
}

#[test]
fn another_process_goes_on_with_what_was_begun() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &ALL).await?;
        let (event, _) = stage.create(&["relay"], &["red"]).await?;
        stage.deploy(&event).await?;
        let made = &stage.jobs(&event)[0];
        let outputs = |job: &Job| {
            let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
            unit["targets"][1]["outputs"].clone()
        };
        let job = interrupted(&stage, made, 1);
        clouds.edit("azure", State::Working(1));
        clouds.unanswered.set(2);
        let kept = RefCell::new(job.clone());
        let engine = stage.others.clone().unwrap();
        let mut retain = |unit| {
            kept.borrow_mut().unit = unit;
            Ok(())
        };
        engine.start(&job, &mut retain).await?;
        // It asked again how far that is, and not for another one.
        assert_eq!(clouds.count("azure"), 1);
        assert_eq!(clouds.requests("PUT", "deploymentStacks").len(), 1);
        assert_eq!(outputs(&kept.borrow()), outputs(made));
        let finished = kept.borrow().clone();
        engine.recover(&finished).await?;

        // What was recorded, but never arrived, is asked for.
        let job = interrupted(&stage, made, 1);
        clouds.made.borrow_mut().retain(|it| it.provider != "azure");
        engine.start(&job, &mut retain).await?;
        assert_eq!(clouds.requests("PUT", "deploymentStacks").len(), 2);

        // Somebody deletes it while it is being made.
        let job = interrupted(&stage, made, 1);
        clouds.edit("azure", State::Deleting(3));
        assert!(engine.start(&job, &mut retain).await.is_err());

        // A provider that does not answer for a while keeps nothing from being made.
        clouds.edit("azure", State::Working(1));
        let job = interrupted(&stage, made, 1);
        clouds.silent.set("azure");
        let error = engine.start(&job, &mut retain).await.unwrap_err();
        assert!(
            error.to_string().contains("connection was reset"),
            "{error}"
        );
        Ok(())
    });
}

#[test]
fn google_cloud_has_to_trust_this_organization_and_no_other() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        let path = "/admin/team-cloud-credentials/gcp";
        let trusted = stage.admin("GET", path, Value::Null).await?.body;
        let arn = format!("arn:aws:sts::{OPERATOR}:federated-user/{GOOGLE}");
        assert_eq!(trusted, json!({ "provider": "gcp", "identity": arn }));

        stage.account().await?;
        connect(&stage, "red", &ALL).await?;
        let (event, _) = stage.create(&[SAMPLE], &["red"]).await?;
        let failure = async || -> Result<String> {
            let shown = detail(&stage, &event).await?;
            let google = target(&shown["composite"], "gcp-hello");
            assert_eq!(google["status"], "FAILED");
            Ok(google["failureReason"].as_str().unwrap().to_owned())
        };
        // It trusts another organization of the same operator.
        clouds.trusted.replace(vec!["tc-of-another".to_owned()]);
        stage.deploy(&event).await?;
        assert!(failure().await?.contains("PERMISSION_DENIED"));

        // It trusts every identity of this operator's AWS account.
        let everybody = [GOOGLE, "tc-stranger"].map(str::to_owned);
        clouds.trusted.replace(everybody.to_vec());
        stage.retry(&event).await?;
        let why = failure().await?;
        assert!(why.ends_with(&format!("Let it trust only {arn}.")), "{why}");
        assert_eq!(clouds.count("gcp"), 0);
        assert!(clouds.bucket.borrow().is_empty());

        clouds.trusted.replace(vec![GOOGLE.to_owned()]);
        stage.retry(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        Ok(())
    });
}

#[test]
fn a_deployment_whose_answer_got_lost_is_not_made_twice() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure", "sakura"]).await?;
        let (event, _) = stage.create(&["relay"], &["red"]).await?;
        clouds.loses.set("azure");
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        assert_eq!(clouds.count("azure"), 1);
        assert_eq!(clouds.requests("PUT", "deploymentStacks").len(), 1);
        Ok(())
    });
}

#[test]
fn what_appears_only_after_its_creation_failed_is_removed_too() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure"]).await?;
        let (event, _) = stage.create(&["hello-azure"], &["red"]).await?;
        clouds.loses.set("azure");
        clouds.delays.set("azure");
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        assert_eq!(clouds.count("azure"), 1);
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED"]);
        assert!(clouds.is_empty());
        Ok(())
    });
}

#[test]
fn what_nobody_can_read_is_removed_all_the_same() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        stage.account().await?;
        connect(&stage, "red", &ALL).await?;
        let (event, _) = stage.create(&[SAMPLE], &["red"]).await?;
        clouds.withholds.set(true);
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        assert_eq!(clouds.deployment("gcp").state, State::Ready);
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED"]);
        assert!(clouds.is_empty());
        Ok(())
    });
}

#[test]
fn another_key_of_sakura_cloud_is_believed_only_for_what_it_finds() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure", "sakura"]).await?;
        let (event, _) = stage.create(&["relay"], &["red"]).await?;
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        let register = async |key: &str| {
            let path = "/admin/team-cloud-credentials/sakura/red";
            let key = json!({ "accessToken": key, "accessTokenSecret": "sakura-secret" });
            stage.admin("PUT", path, key).await.map(drop)
        };
        // That of another account finds nothing, which does not mean that nothing is left.
        register("elsewhere-key").await?;
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        let shown = detail(&stage, &event).await?.to_string();
        assert!(shown.contains("another place"), "{shown}");
        assert_eq!(clouds.count("sakura"), 1);
        // A new key of the same account does.
        register("second-key").await?;
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED"]);
        assert!(clouds.is_empty());
        Ok(())
    });
}

#[test]
fn what_another_connection_leads_to_is_never_removed() {
    run(async {
        let stage = Stage::everywhere().await?;
        let clouds = stage.clouds.clone().unwrap();
        connect(&stage, "red", &["azure"]).await?;
        let (event, _) = stage.create(&["hello-azure"], &["red"]).await?;
        stage.deploy(&event).await?;
        let path = "/admin/team-cloud-credentials/azure/red";
        let mut elsewhere = connection("azure");
        elsewhere["resourceGroup"] = "blue-group".into();
        stage.admin("PUT", path, elsewhere).await?;
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        let shown = detail(&stage, &event).await?.to_string();
        assert!(shown.contains("another place"), "{shown}");
        assert!(clouds.requests("DELETE", "").is_empty());

        connect(&stage, "red", &["azure"]).await?;
        // One of the same name that belongs to somebody else stays, too.
        let tags = clouds.deployment("azure").body["tags"].clone();
        let tag = |tags: Value| clouds.made.borrow_mut()[0].body["tags"] = tags;
        tag(json!({ "tenkacloud-job": "another" }));
        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        assert!(clouds.requests("DELETE", "").is_empty());
        tag(tags);
        stage.remove(&event).await?;
        assert!(clouds.is_empty());
        Ok(())
    });
}

#[test]
fn problems_that_cannot_run_are_left_out_with_a_reason() {
    let offer = |other_clouds: bool, amazon: bool| {
        let features = Features {
            other_clouds,
            amazon,
            ..Features::default()
        };
        let offer = stack_offer(&[snapshot()], &features).unwrap();
        let mut names: Vec<String> = offer
            .problems
            .iter()
            .map(|it| it.problem_id.clone())
            .collect();
        names.sort();
        (names, offer.left_out)
    };
    let (offered, left_out) = offer(true, true);
    assert_eq!(offered, ["hello-azure", "hub", "relay", SAMPLE]);
    let reason = |id: &str| {
        let mut found = left_out.iter().filter(|it| it.problem_id == id);
        found.next().unwrap().reason.clone()
    };
    assert!(reason("relay-flag").contains("names no target of a composite problem"));
    // No machine compiles it: one lacks the compiler, and the other is told to fetch nothing.
    assert!(reason("needs-registry").contains("bicep"));
    assert!(reason("outside").contains("no file of the problem"));
    // Google Cloud and AWS both need the operator's own account.
    let (offered, left_out) = offer(true, false);
    assert_eq!(offered, ["hello-azure", "relay"]);
    let needs = left_out.iter().find(|it| it.problem_id == SAMPLE).unwrap();
    assert!(needs.lacks == "amazon" && needs.reason.contains("the operator's AWS account"));
    let (offered, _) = offer(false, true);
    assert!(offered.is_empty());
}
