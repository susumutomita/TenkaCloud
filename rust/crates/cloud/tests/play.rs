//! What a team sees and scores, and the short-lived AWS sessions it may receive.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{
    ACCOUNT, DEPLOY_ROLE, Flag, REGION, Simulator, TENKACLOUD_SIMULATOR, flag_of,
};
use support::{
    ENDPOINT, Entrant, START, Stage, metadata, platform, refusal, request, run, snapshot,
};
use tenkacloud_cloud::stack_offer;
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::error::Result;
use tenkacloud_core::js::iso;
use tenkacloud_core::model::{EventStatus, Job, JobOperation, JobStatus};
use tenkacloud_https::message::Response;

const ID: &str = "sample-parameter";
const TEAMS: [&str; 2] = ["alpha", "beta"];

async fn submit(stage: &Stage, team: &Entrant, flag: &str) -> Result<Value> {
    let body = json!({ "problemId": ID, "flag": flag });
    stage.post(team, "/portal/me/submit-flag", body).await
}

fn stack(stage: &Stage, team: &Entrant) -> String {
    let unit: Value = serde_json::from_str(&stage.job(team, ID).unit.unwrap()).unwrap();
    unit["stackName"].as_str().unwrap().to_owned()
}

async fn problem(stage: &Stage, team: &Entrant) -> Value {
    stage.get(team, "/portal/me").await.unwrap()["problems"][0].clone()
}

/// `(source, points, hint)` of the team's score events, newest first.
fn history(stage: &Stage, team: &Entrant) -> Vec<(String, f64, Option<String>)> {
    let events = stage.team(team).score_events.into_iter();
    let events = events.map(|event| (event.source, event.points.0, event.hint_id));
    events.collect()
}

#[test]
fn a_team_sees_its_stack_without_the_flag() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, teams) = stage.play(&[ID], &TEAMS).await?;
        let name = stack(&stage, &teams[0]);
        let source = metadata("challenges/sample-parameter");
        let hint = |index: usize| {
            let hint = &source["scoring"]["hints"][index];
            json!({ "id": hint["id"], "penalty": hint["penalty"], "revealed": false })
        };
        let view = problem(&stage, &teams[0]).await;
        let log = &view["deployLog"];
        let id = |value: &Value| value.as_str().is_some_and(|id| id.len() == 64);
        assert!(id(&log["cursor"]) && id(&log["entries"][0]["id"]));
        let english = &source["i18n"]["en"];
        assert_eq!(
            view,
            json!({
                "jobId": stage.job(&teams[0], ID).job_id,
                "problemId": ID,
                "name": source["name"],
                "instructions": source["instructions"],
                "i18n": {
                    "en": { "name": english["name"], "instructions": english["instructions"] },
                },
                "region": REGION,
                "awsAccountId": ACCOUNT,
                "consoleKind": "simulator",
                "accessCapabilities": ["console", "cli-credentials"],
                "provider": "aws",
                "status": "COMPLETE",
                "stackOutputs": {
                    "ParameterName": format!("/{name}/hello"),
                    "ParticipantViewerRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/{name}-viewer"),
                },
                "score": 0,
                "scoring": {
                    "kind": "flag",
                    "points": 100,
                    "flagSubmitted": false,
                    "hints": [hint(0), hint(1)],
                },
                "deployLog": {
                    "cursor": log["cursor"],
                    "entries": [{
                        "id": log["entries"][0]["id"],
                        "timestamp": "2026-01-01T00:00:00.000Z",
                        "source": "deployment",
                        "level": "success",
                        "message": format!("{name} (AWS::CloudFormation::Stack): CREATE_COMPLETE"),
                    }],
                },
                "eventStartsAt": stage.store.event(&event)?.starts_at,
                "expiresAt": stage.store.event(&event)?.expires_at,
            })
        );
        Ok(())
    });
}

#[test]
fn a_flag_scores_once_and_never_for_another_team() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let [alpha, beta] = &teams[..] else {
            panic!("two teams")
        };
        for wrong in 1..=2 {
            let flag = if wrong == 1 {
                "TC{guess}".to_owned()
            } else {
                flag_of(&stack(&stage, beta))
            };
            let expected = json!({ "kind": "wrong", "scoreDelta": -5, "wrongCount": wrong, "totalScore": -5 * wrong });
            assert_eq!(submit(&stage, alpha, &flag).await?, expected);
        }
        let flag = format!("  {}\n", flag_of(&stack(&stage, alpha)));
        let scored = submit(&stage, alpha, &flag).await?;
        assert_eq!(
            scored,
            json!({ "kind": "ok", "scoreDelta": 100, "totalScore": 90 })
        );
        let again = submit(&stage, alpha, &flag).await?;
        assert_eq!(again, json!({ "kind": "already_scored", "totalScore": 90 }));
        // Grading uses the retained flag and asks the Simulator for nothing.
        assert!(stage.simulator.take().is_empty());

        let team = stage.team(alpha);
        assert_eq!((team.score.0, team.completed_problems), (90.0, 1));
        let sources: Vec<_> = history(&stage, alpha)
            .into_iter()
            .map(|event| event.0)
            .collect();
        assert_eq!(sources, ["flag", "flag-wrong", "flag-wrong"]);
        let view = problem(&stage, alpha).await;
        assert_eq!(view["score"], 90);
        assert_eq!(view["lastResult"], "ok");
        assert_eq!(view["scoring"]["flagSubmitted"], true);
        let board = stage.get(beta, "/portal/leaderboard").await?;
        assert_eq!(board["entries"][0]["teamName"], "alpha");
        assert_eq!(board["entries"][0]["score"], 90);
        assert_eq!(board["entries"][1]["score"], 0);
        Ok(())
    });
}

#[test]
fn a_hint_is_charged_once_and_reveals_only_itself() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let alpha = &teams[0];
        let source = metadata("challenges/sample-parameter");
        let content = &source["scoring"]["hints"][0]["content"];
        let english = json!({ "en": { "content": source["i18n"]["en"]["hints"][0]["content"] } });
        let at = iso(stage.platform.now.get());
        let reveal = async |hint: &str| {
            let path = format!("/portal/me/problems/{ID}/hints/{hint}/reveal");
            stage.post(alpha, &path, json!({})).await
        };
        let answer = |kind: &str, penalty: i64| {
            json!({
                "kind": kind, "content": content, "i18n": english,
                "penaltyApplied": penalty, "revealedAt": at, "totalScore": -20,
            })
        };
        assert_eq!(reveal("hint-1").await?, answer("ok", 20));
        stage.advance(1000);
        assert_eq!(reveal("hint-1").await?, answer("already_revealed", 0));
        assert_eq!(
            refusal(reveal("hint-9").await).0,
            (404, "unknown_hint".into())
        );
        assert_eq!(
            history(&stage, alpha),
            [("hint".into(), -20.0, Some("hint-1".into()))]
        );
        assert!(stage.simulator.take().is_empty());
        let view = problem(&stage, alpha).await;
        assert_eq!(
            view["scoring"]["hints"],
            json!([
                {
                    "id": "hint-1", "penalty": 20, "revealed": true,
                    "content": content, "revealedAt": at, "i18n": english,
                },
                { "id": "hint-2", "penalty": 30, "revealed": false },
            ])
        );
        assert_eq!(view.get("lastScoredAt"), None);
        Ok(())
    });
}

#[test]
fn hints_lower_the_team_below_an_idle_team_before_the_full_award() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, teams) = stage.play(&[ID], &TEAMS).await?;
        let alpha = &teams[0];
        for (hint, total) in [("hint-1", -20), ("hint-2", -50)] {
            let path = format!("/portal/me/problems/{ID}/hints/{hint}/reveal");
            assert_eq!(
                stage.post(alpha, &path, json!({})).await?["totalScore"],
                total
            );
            assert_eq!(stage.get(alpha, "/portal/me").await?["totalScore"], total);
            stage.advance(1000);
        }
        let board = stage.get(alpha, "/portal/leaderboard").await?;
        assert_eq!(board["entries"][0]["teamName"], "beta");
        assert_eq!(board["entries"][0]["score"], 0);
        assert_eq!(board["entries"][1]["score"], -50);
        let path = format!("/events/{event}?withScoreEvents=true");
        let report = stage.admin("GET", &path, Value::Null).await?.body;
        let team = report["scoreEventsByTeam"]
            .as_array()
            .unwrap()
            .iter()
            .find(|team| team["teamId"] == alpha.team_id)
            .unwrap();
        assert_eq!(team["projectedTotal"], -50);
        assert_eq!(team["projectedByProblem"][ID], -50);

        let right = flag_of(&stack(&stage, alpha));
        assert_eq!(submit(&stage, alpha, &right).await?["totalScore"], 50);
        let history = stage.get(alpha, "/portal/me/score-events").await?;
        let entries = history["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        let mut total = 0;
        for change in entries.iter().rev() {
            total += change["points"].as_i64().unwrap();
            assert_eq!(change["projectedTotal"], total);
        }
        assert_eq!(total, 50);
        Ok(())
    });
}

#[test]
fn a_blank_flag_output_is_never_matched_by_an_empty_answer() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        stage.edit_unit(&stage.job(&teams[0], ID), |unit| {
            unit["outputs"]["ParameterValue"] = " ".into();
        });
        let refused = submit(&stage, &teams[0], "").await;
        assert_eq!(refusal(refused).0, (409, "not_deployed".into()));
        assert!(history(&stage, &teams[0]).is_empty());
        Ok(())
    });
}

#[test]
fn a_problem_and_its_score_stay_visible_when_logs_fail() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let team = &teams[0];
        submit(&stage, team, &flag_of(&stack(&stage, team))).await?;
        let before = problem(&stage, team).await;
        for operation in ["AssumeRole", "DescribeStacks", "DescribeStackEvents"] {
            stage.simulator.fail(operation);
            let mut expected = before.clone();
            expected["deployLog"] = json!({ "cursor": "", "entries": [], "error": "unavailable" });
            assert_eq!(problem(&stage, team).await, expected);
            stage.simulator.heal();
            assert_eq!(problem(&stage, team).await, before);
        }
        Ok(())
    });
}

fn access_path(kind: &str, job: &Job) -> String {
    let path = if kind == "cli" {
        "cli-credentials"
    } else {
        "console-signin-url"
    };
    format!("/portal/me/{path}?jobId={}", job.job_id)
}

#[test]
fn a_team_receives_only_its_own_viewer_session() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let own = stage.job(&teams[0], ID);
        let answer = stage.get(&teams[0], &access_path("console", &own)).await?;
        let login = format!("{ENDPOINT}/_simulator/login#handoff={}", "h".repeat(43));
        assert_eq!(answer["loginUrl"], login);

        let viewer = format!(
            "arn:aws:iam::{ACCOUNT}:role/{}-viewer",
            stack(&stage, &teams[0])
        );
        let session = format!("tc-{}-{}", &teams[0].team_id[16..], own.job_id);
        let external_id = stage.hosting.account_connection().external_id().to_owned();
        let calls = stage.simulator.take();
        let sessions = [(DEPLOY_ROLE, &external_id), (viewer.as_str(), &own.job_id)];
        for (call, (role, external_id)) in calls.iter().zip(sessions) {
            assert_eq!(call.operation, "AssumeRole");
            assert_eq!(call.field("RoleArn"), role);
            assert_eq!(call.field("ExternalId"), external_id);
            assert_eq!(call.field("DurationSeconds"), "3600");
            assert_eq!(call.field("RoleSessionName"), session);
        }
        // Only the viewer's session reaches the Console, for this team's own parameter.
        let handoff = &calls[2];
        assert_eq!(handoff.operation, "_simulator/v1/console-handoffs");
        assert_eq!(handoff.caller, viewer);
        let parameter = format!("/{}/hello", stack(&stage, &teams[0]));
        assert_eq!(
            handoff.body,
            json!({ "ParameterName": parameter, "Region": REGION })
        );

        let answer = stage.get(&teams[0], &access_path("cli", &own)).await?;
        assert_eq!(
            answer,
            json!({ "credentials": {
                "accessKeyId": viewer.replace('/', "."),
                "secretAccessKey": "role-secret",
                "sessionToken": "role-token",
                "expiration": iso(START + 3_600_000 + (stage.platform.now.get() - START)),
                "region": REGION,
                "awsAccountId": ACCOUNT,
                "simulator": true,
                "endpointUrl": ENDPOINT,
            } })
        );

        stage.simulator.take();
        let other = access_path("console", &stage.job(&teams[1], ID));
        assert_eq!(refusal(stage.get(&teams[0], &other).await).0.0, 403);
        let target = access_path("console", &own);
        for smuggled in [
            "roleArn=arn:aws:iam::111111111111:role/Admin",
            "accountId=222222222222",
        ] {
            let refused = stage.get(&teams[0], &format!("{target}&{smuggled}")).await;
            assert_eq!(refusal(refused).0.0, 400);
        }
        assert!(stage.simulator.take().is_empty());
        Ok(())
    });
}

#[test]
fn a_withdrawn_environment_never_hands_out_a_session() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let team = &teams[0];
        let job = stage.job(team, ID);
        for status in [
            JobStatus::Pending,
            JobStatus::Failed,
            JobStatus::Stopped,
            JobStatus::Deleting,
        ] {
            stage.store.put_job(&Job {
                status,
                ..job.clone()
            })?;
            assert_eq!(
                refusal(stage.get(team, &access_path("cli", &job)).await)
                    .0
                    .0,
                409
            );
        }
        // Not the team's own viewer role in the team's own account.
        let foreign = [
            Value::Null,
            "arn:aws:iam::222222222222:role/viewer".into(),
            DEPLOY_ROLE.into(),
            "https://evil.example".into(),
        ];
        for viewer in foreign {
            stage.edit_unit(&job, |unit| {
                unit["outputs"]["ParticipantViewerRoleArn"] = viewer
            });
            assert_eq!(
                refusal(stage.get(team, &access_path("cli", &job)).await)
                    .0
                    .0,
                409
            );
        }
        for (key, value) in [
            ("region", "ap-northeast-1.evil.example"),
            ("roleArn", "arn"),
        ] {
            stage.edit_unit(&job, |unit| unit[key] = value.into());
            assert_eq!(
                refusal(stage.get(team, &access_path("cli", &job)).await)
                    .0
                    .0,
                409
            );
        }
        assert!(stage.simulator.take().is_empty());

        // Each change arrives while the first role session is being issued.
        let original = stage.team(team);
        type Change = fn(&Stage, &str, &Job);
        let changes: [Change; 3] = [
            |stage, _, job| {
                let operation = Some(JobOperation::Teardown);
                stage
                    .store
                    .put_job(&Job {
                        operation,
                        ..job.clone()
                    })
                    .unwrap();
            },
            |stage, event, _| {
                let mut event = stage.store.event(event).unwrap();
                event.status = EventStatus::Ended;
                stage.store.put_event(&event).unwrap();
            },
            |stage, _, job| {
                let mut team = stage.store.team(&job.team_id).unwrap();
                team.aws.as_mut().unwrap().account_id = "333333333333".into();
                stage.store.put_team(&team).unwrap();
            },
        ];
        let playing = stage.store.event(&event)?;
        let stage = Rc::new(stage);
        for change in changes {
            for kind in ["cli", "console"] {
                stage.store.put_job(&job)?;
                stage.store.put_event(&playing)?;
                stage.store.put_team(&original)?;
                let (owner, event, own) = (Rc::downgrade(&stage), event.clone(), job.clone());
                let once = Cell::new(true);
                stage.simulator.on(move |call| {
                    if call.operation == "AssumeRole" && once.replace(false) {
                        change(&owner.upgrade().unwrap(), &event, &own);
                    }
                    async { None }
                });
                assert_eq!(
                    refusal(stage.get(team, &access_path(kind, &job)).await).0.0,
                    409
                );
                assert_eq!(stage.simulator.operations(), ["AssumeRole"]);
            }
        }
        stage.simulator.heal();
        Ok(())
    });
}

#[test]
fn a_refused_role_names_its_stage_and_never_the_cause() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let job = stage.job(&teams[0], ID);
        for (stage_name, role) in [
            ("competitor", DEPLOY_ROLE),
            ("participant_viewer", "-viewer"),
        ] {
            for expired in [false, true] {
                stage.simulator.on(move |call| {
                    let failed = call.field("RoleArn").ends_with(role);
                    let answer = if expired {
                        let expiration = iso(START - 1000);
                        format!(
                            "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>LEAKED</AccessKeyId><SecretAccessKey>LEAKED</SecretAccessKey><SessionToken>LEAKED</SessionToken><Expiration>{expiration}</Expiration></Credentials></AssumeRoleResult></AssumeRoleResponse>"
                        )
                    } else {
                        "<ErrorResponse><Error><Code>X</Code><Message>LEAKED</Message></Error></ErrorResponse>".into()
                    };
                    let status = if expired { 200 } else { 403 };
                    async move { failed.then(|| Ok(Response::new(status, answer))) }
                });
                let asked = request("GET", &access_path("cli", &job), &teams[0].session, None);
                let answer = stage.host.participant(asked).await?;
                assert_eq!(answer.status, 500);
                assert_eq!(answer.body["error"], "assume_role_failed");
                assert_eq!(answer.body["stage"], stage_name);
                assert!(!answer.body.to_string().contains("LEAKED"));
            }
        }
        Ok(())
    });
}

#[test]
fn what_tenkacloud_simulator_advertises_is_offered() {
    run(async {
        let platform = platform();
        let simulator = Simulator::new(platform.clone());
        *simulator.capabilities.borrow_mut() = serde_json::from_str(TENKACLOUD_SIMULATOR)?;
        let stage = Stage::start(simulator, platform).await?;
        let offered = stack_offer(&[snapshot()], stage.hosting.features())?;
        let problems: Vec<&str> = offered
            .problems
            .iter()
            .map(|problem| &*problem.problem_id)
            .collect();
        assert_eq!(
            problems,
            ["sample-function", "sample-page", "sample-parameter"]
        );
        let reason = |id: &str| {
            let mut left_out = offered.left_out.iter();
            let found = left_out.find(|it| it.problem_id == id).unwrap();
            (&*found.lacks, &*found.reason)
        };
        let (lacks, says) = reason("sample-server");
        assert!(lacks == "machine" && says.contains("--battle-bundle"));
        // It creates the web ACL, but participants could not change it with their own keys.
        let expected = "participants need wafv2, which the Simulator does not offer them";
        assert_eq!(reason("sample-questions"), ("amazon", expected));
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let view = problem(&stage, &teams[0]).await;
        let access = json!(["console", "cli-credentials"]);
        assert_eq!(view["accessCapabilities"], access);
        Ok(())
    });
}

#[test]
fn a_simulator_offers_only_what_it_advertises() {
    run(async {
        let platform = platform();
        let simulator = Simulator::new(platform.clone());
        *simulator.capabilities.borrow_mut() = json!({ "cloudFormation": { "version": 1, "resourceTypes": ["AWS::IAM::Role", "AWS::SSM::Parameter"] } });
        let stage = Stage::start(simulator, platform).await?;
        let offered: Vec<String> = stage
            .engine
            .catalog()
            .iter()
            .map(|problem| problem.problem_id.clone())
            .collect();
        assert_eq!(offered, ["sample-parameter"]);
        let (_, teams) = stage.play(&[ID], &TEAMS[..1]).await?;
        let view = problem(&stage, &teams[0]).await;
        assert_eq!(view["accessCapabilities"], json!(["cli-credentials"]));
        let job = stage.job(&teams[0], ID);
        stage.simulator.take();
        let refused = stage.get(&teams[0], &access_path("console", &job)).await;
        assert_eq!(refusal(refused).0, (409, "console_unavailable".into()));
        assert!(stage.simulator.take().is_empty());
        stage.get(&teams[0], &access_path("cli", &job)).await?;

        // A saved job of a problem this Simulator cannot run keeps its record and gets no request.
        let full = Stage::plain().await?;
        let lambda = full.engine.catalog();
        let lambda = lambda
            .iter()
            .find(|problem| problem.problem_id == "sample-function");
        let saved = Job {
            problem_id: "sample-function".into(),
            definition: lambda.unwrap().definition.clone(),
            ..job.clone()
        };
        // Neither does a job whose record and pinned definition disagree.
        let mismatched = Job {
            definition: job.definition.clone(),
            ..saved.clone()
        };
        stage.simulator.take();
        for job in [&saved, &mismatched] {
            let engine = &stage.engine;
            let refused = [
                engine
                    .start(job, &mut |_| panic!("ownership changed"))
                    .await,
                engine.recover(job).await,
                engine.stop(job).await,
            ];
            for refused in refused {
                assert_eq!(
                    refusal(refused).0,
                    (409, "simulator_problem_unsupported".into())
                );
            }
        }
        assert!(stage.simulator.take().is_empty());
        Ok(())
    });
}

#[test]
fn the_lambda_problem_scores_its_own_output() {
    run(async {
        let stage = Stage::plain().await?;
        stage.simulator.flag.set(Flag::Present);
        let id = "sample-function";
        let (_, teams) = stage.play(&[id], &TEAMS[..1]).await?;
        let view = problem(&stage, &teams[0]).await;
        let outputs = view["stackOutputs"].as_object().unwrap();
        let name = outputs["FunctionName"].as_str().unwrap();
        let shown: Vec<_> = outputs.keys().map(String::as_str).collect();
        assert_eq!(shown, ["ParticipantViewerRoleArn", "FunctionName"]);
        // No parameter to open: the function is reached with CLI credentials.
        assert_eq!(view["accessCapabilities"], json!(["cli-credentials"]));
        let body = json!({ "problemId": id, "flag": flag_of(name) });
        assert_eq!(
            stage
                .post(&teams[0], "/portal/me/submit-flag", body)
                .await?["kind"],
            "ok"
        );
        Ok(())
    });
}
