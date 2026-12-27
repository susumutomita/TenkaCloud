//! Stacks from creation to removal, through the host's own API.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use support::simulator::{
    ACCOUNT, Creation, DEPLOY_ROLE, Flag, JOB_TAG, OPERATOR, event_page, flag_of, parameters,
};
use support::{Stage, fault, refusal, run, template};
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::model::{Job, JobOperation, JobStatus};

const TEAMS: [&str; 2] = ["team-a", "team-b"];

#[test]
fn each_team_gets_its_own_stack_which_is_removed_again() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let verified = stage.simulator.take();
        assert_eq!(verified.last().unwrap().field("RoleArn"), DEPLOY_ROLE);
        let (event, teams) = stage.create(&["sample-parameter"], &TEAMS).await?;
        stage.deploy(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE", "COMPLETE"]);

        let external_id = stage.hosting.account_connection().external_id().to_owned();
        for session in stage.simulator.made("AssumeRole") {
            assert_eq!(session.field("RoleArn"), DEPLOY_ROLE);
            assert_eq!(session.field("ExternalId"), external_id);
            assert_eq!(session.field("DurationSeconds"), "900");
        }
        // Teams share an account, so only the stack's name and ownership tag keep them apart.
        let created = stage.simulator.made("CreateStack");
        assert_eq!(created.len(), 2);
        for team in &teams {
            let job = stage.job(team, "sample-parameter");
            let slug = stage.team(team).internal_slug;
            let name = format!(
                "tc-sample-parameter-{slug}-{}",
                job.job_id[14..].to_lowercase()
            );
            let stack = created.iter().find(|call| call.field("StackName") == name);
            let stack = stack.unwrap();
            assert_eq!(stack.field("Tags.member.1.Key"), JOB_TAG);
            assert_eq!(stack.field("Tags.member.1.Value"), job.job_id);
            assert_eq!(
                stack.field("TemplateBody"),
                template("challenges/sample-parameter")
            );
            assert_eq!(stack.field("Capabilities.member.1"), "CAPABILITY_NAMED_IAM");
            let given = parameters(stack);
            assert_eq!(given["NamePrefix"], name);
            assert_eq!(given["TenkaCloudAccountId"], OPERATOR);
            assert_eq!(given["ExternalId"], job.job_id);
            let seed = &given["FlagSeed"];
            assert!(seed.len() == 32 && seed.bytes().all(|b| b.is_ascii_alphanumeric()));
            let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
            assert_eq!(unit["outputs"]["ParameterValue"], flag_of(&name));
            assert_eq!(unit["accountId"], ACCOUNT);
            assert_eq!(
                refusal(stage.engine.surface(&job)).0,
                (409, "console_unavailable".into())
            );
        }
        let seeds = created
            .iter()
            .map(|stack| parameters(stack)["FlagSeed"].clone());
        assert_eq!(seeds.collect::<BTreeSet<_>>().len(), 2);

        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED", "DELETED"]);
        assert_eq!(
            stage.simulator.statuses(),
            ["DELETE_COMPLETE", "DELETE_COMPLETE"]
        );
        // Deletion names the recorded ID: a later stack of the same name is another one.
        let deleted = stage.simulator.made("DeleteStack");
        assert!(
            deleted
                .iter()
                .all(|call| call.field("StackName").starts_with("arn:aws:"))
        );
        Ok(())
    });
}

#[test]
fn no_team_waits_for_the_stack_of_another() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let (event, _) = stage.create(&["sample-parameter"], &TEAMS).await?;
        // Neither creation is answered before both have begun.
        let both = Rc::new(tokio::sync::Barrier::new(2));
        *stage.simulator.hook.borrow_mut() = Some(Rc::new(move |call| {
            let creates = call.operation == "CreateStack";
            let both = Rc::clone(&both);
            Box::pin(async move {
                if creates {
                    both.wait().await;
                }
                None
            })
        }));
        let deployed = tokio::time::timeout(Duration::from_secs(30), stage.deploy(&event));
        deployed.await.expect("one waits for the other")?;
        assert_eq!(stage.job_states(&event), ["COMPLETE", "COMPLETE"]);
        Ok(())
    });
}

#[test]
fn a_restarted_host_keeps_its_external_id_and_its_running_stacks() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, _) = stage.play(&["sample-parameter"], &TEAMS[..1]).await?;
        let external_id = stage.hosting.account_connection().external_id().to_owned();
        let before = stage.jobs(&event);
        // An older revision could persist a stop that a cloud environment never supported.
        stage.store.put_job(&Job {
            operation: Some(JobOperation::Stop),
            ..before[0].clone()
        })?;
        let stage = stage.restart().await?;
        assert_eq!(
            stage.hosting.account_connection().external_id(),
            external_id
        );
        assert_eq!(stage.jobs(&event), before);
        assert_eq!(stage.simulator.statuses(), ["CREATE_COMPLETE"]);

        let path = format!("/events/{event}/deployments/{}/stop", before[0].job_id);
        let (refused, message) = refusal(stage.admin("POST", &path, Value::Null).await);
        assert_eq!(refused.0, 409);
        assert_eq!(
            message,
            "This environment cannot be paused. Tear it down instead."
        );
        assert_eq!(refusal(stage.engine.pause(&before[0]).await).0.0, 409);
        assert!(stage.simulator.take().is_empty());
        stage.remove(&event).await?;
        assert_eq!(stage.simulator.statuses(), ["DELETE_COMPLETE"]);
        Ok(())
    });
}

#[test]
fn a_failed_creation_is_reported_and_its_stack_is_still_removed() {
    run(async {
        for creation in [Creation::RollsBack, Creation::LosesResponse] {
            let stage = Stage::plain().await?;
            stage.account().await?;
            stage.simulator.creation.set(creation);
            let (event, _) = stage.create(&["sample-parameter"], &TEAMS).await?;
            stage.deploy(&event).await?;
            assert_eq!(stage.job_states(&event), ["FAILED", "FAILED"]);
            if creation == Creation::RollsBack {
                let reason = "ended ROLLBACK_COMPLETE: The following resource(s) failed.";
                assert!(
                    stage.jobs(&event)[0]
                        .error
                        .as_deref()
                        .unwrap()
                        .contains(reason)
                );
            }
            stage.remove(&event).await?;
            assert_eq!(stage.job_states(&event), ["DELETED", "DELETED"]);
            assert_eq!(
                stage.simulator.statuses(),
                ["DELETE_COMPLETE", "DELETE_COMPLETE"]
            );
        }
        Ok(())
    });
}

#[test]
fn a_stack_without_its_flag_fails_and_a_retry_replaces_it() {
    run(async {
        for flag in [Flag::Missing, Flag::Blank] {
            let stage = Stage::plain().await?;
            stage.account().await?;
            stage.simulator.flag.set(flag);
            let (event, _) = stage.create(&["sample-parameter"], &TEAMS[..1]).await?;
            stage.deploy(&event).await?;
            assert_eq!(stage.job_states(&event), ["FAILED"]);
            let error = stage.jobs(&event)[0].error.clone().unwrap();
            assert!(
                error.ends_with("has no ParameterValue flag output."),
                "{error}"
            );

            stage.simulator.flag.set(Flag::Present);
            stage.retry(&event).await?;
            assert_eq!(stage.job_states(&event), ["COMPLETE"]);
            assert_eq!(
                stage.simulator.statuses(),
                ["DELETE_COMPLETE", "CREATE_COMPLETE"]
            );
        }
        Ok(())
    });
}

#[test]
fn events_with_the_same_team_names_do_not_share_stacks() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let (first, _) = stage.create(&["sample-parameter"], &TEAMS).await?;
        let (second, _) = stage.create(&["sample-parameter"], &TEAMS).await?;
        stage.deploy(&first).await?;
        stage.deploy(&second).await?;
        stage.remove(&first).await?;
        let expected = [
            "DELETE_COMPLETE",
            "DELETE_COMPLETE",
            "CREATE_COMPLETE",
            "CREATE_COMPLETE",
        ];
        assert_eq!(stage.simulator.statuses(), expected);
        assert_eq!(stage.job_states(&second), ["COMPLETE", "COMPLETE"]);
        Ok(())
    });
}

#[test]
fn a_stack_of_someone_else_is_neither_scored_nor_deleted() {
    run(async {
        for tags in [&[][..], &[(JOB_TAG, "another-job")]] {
            let stage = Stage::plain().await?;
            stage.account().await?;
            let simulator = Rc::downgrade(&stage.simulator);
            stage.simulator.on(move |call| {
                if call.operation == "CreateStack" {
                    simulator
                        .upgrade()
                        .unwrap()
                        .seed(call.field("StackName"), tags);
                }
                async { None }
            });
            let (event, teams) = stage.create(&["sample-parameter"], &TEAMS[..1]).await?;
            stage.deploy(&event).await?;
            assert_eq!(stage.job_states(&event), ["FAILED"]);
            let guess = json!({ "problemId": "sample-parameter", "flag": "TC{guess}" });
            let context = stage.context(&teams[0]);
            let refused = stage
                .engine
                .submit(&context, guess.as_object().unwrap())
                .await;
            assert_eq!(refusal(refused).0, (409, "not_deployed".into()));
            stage.remove(&event).await?;
            assert_eq!(stage.job_states(&event), ["DELETED"]);
            assert_eq!(stage.simulator.statuses(), ["CREATE_COMPLETE"]);
        }
        Ok(())
    });
}

#[test]
fn recovery_refuses_a_stack_that_changed_owner_or_disappeared() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, _) = stage.play(&["sample-parameter"], &TEAMS[..1]).await?;
        stage
            .simulator
            .edit(|stack| stack.tags = vec![(JOB_TAG.into(), "another-job".into())]);
        // The bootstrap stack belongs to the installation and keeps its own tag.
        stage.simulator.stacks.borrow_mut().remove(0);
        let stage = stage.restart().await?;
        let error = stage.jobs(&event)[0].error.clone().unwrap();
        assert!(error.contains("does not belong to job"), "{error}");
        stage.remove(&event).await?;
        let kept = stage.simulator.exercises();
        assert_eq!(kept[0].status, "CREATE_COMPLETE");

        let stage = Stage::plain().await?;
        let (event, _) = stage.play(&["sample-parameter"], &TEAMS[..1]).await?;
        stage.simulator.edit(|stack| {
            if stack.name != "tc-simulator-bootstrap" {
                stack.status = "DELETE_COMPLETE".into();
            }
        });
        let stage = stage.restart().await?;
        assert_eq!(stage.job_states(&event), ["FAILED"]);
        assert!(
            stage.jobs(&event)[0]
                .error
                .as_deref()
                .unwrap()
                .ends_with(" is gone.")
        );
        Ok(())
    });
}

#[test]
fn a_stack_that_finished_while_the_host_was_down_is_retried() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let (event, teams) = stage.create(&["sample-parameter"], &TEAMS[..1]).await?;
        stage.deploy(&event).await?;
        let job = stage.job(&teams[0], "sample-parameter");
        let interrupted = stage.edit_unit(&job, |unit| {
            unit.as_object_mut().unwrap().remove("outputs");
        });
        let status = JobStatus::InProgress;
        stage.store.put_job(&Job {
            status,
            ..interrupted
        })?;
        let stage = stage.restart().await?;
        let error = stage.jobs(&event)[0].error.clone().unwrap();
        assert!(
            error.ends_with("has no retained ParameterValue flag output."),
            "{error}"
        );
        stage.retry(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        assert_eq!(
            stage.simulator.statuses(),
            ["DELETE_COMPLETE", "CREATE_COMPLETE"]
        );
        Ok(())
    });
}

#[test]
fn a_real_aws_stack_of_an_older_revision_is_never_touched() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, teams) = stage.play(&["sample-parameter"], &TEAMS[..1]).await?;
        let job = stage.job(&teams[0], "sample-parameter");
        let job = stage.edit_unit(&job, |unit| unit["accountId"] = "111122223333".into());
        let engine = &stage.engine;
        let refused = [
            engine.recover(&job).await,
            engine.resume(&job).await,
            engine.stop(&job).await,
            engine
                .start(&job, &mut |_| panic!("ownership changed"))
                .await,
        ];
        for refused in refused {
            assert_eq!(refusal(refused).0, (503, "aws_not_configured".into()));
        }
        stage.remove(&event).await?;
        // Teardown reported as done would drop the only record of that stack.
        assert_ne!(stage.job_states(&event), ["DELETED"]);
        assert_eq!(stage.jobs(&event)[0].unit, job.unit);
        assert!(stage.simulator.take().is_empty());
        Ok(())
    });
}

#[test]
fn deployment_logs_come_only_from_the_teams_own_stack() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&["sample-parameter"], &TEAMS).await?;
        let path = |job: &Job| format!("/portal/me/deploy-logs?jobId={}", job.job_id);
        let own = stage.job(&teams[0], "sample-parameter");
        let other = stage.job(&teams[1], "sample-parameter");
        let body = stage.get(&teams[0], &path(&own)).await?;
        assert_eq!(body["jobId"], own.job_id);
        assert_eq!(body["complete"], true);
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(
            entries[0]["message"]
                .as_str()
                .unwrap()
                .ends_with(": CREATE_COMPLETE")
        );
        assert!(!body.to_string().contains("TC{"));
        assert_eq!(refusal(stage.get(&teams[0], &path(&other)).await).0.0, 403);

        let owner = own.job_id.clone();
        let next = other.job_id.clone();
        stage.simulator.edit(|stack| {
            for (_, tag) in stack.tags.iter_mut().filter(|(_, tag)| *tag == owner) {
                tag.clone_from(&next);
            }
        });
        let changed = fault(stage.get(&teams[0], &path(&own)).await);
        assert!(changed.contains("does not belong"), "{changed}");
        Ok(())
    });
}

#[test]
fn a_page_of_logs_never_skips_an_event_before_the_next_provider_page() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&["sample-parameter"], &TEAMS[..1]).await?;
        let job = stage.job(&teams[0], "sample-parameter");
        stage.simulator.on(|call| {
            let later = call.field("NextToken") == "provider-next";
            let stack = call.field("StackName").to_owned();
            let page = (call.operation == "DescribeStackEvents").then(|| {
                let range = if later { 251..258 } else { 0..251 };
                let ids: Vec<String> = range.clone().map(|id| format!("event-{id}")).collect();
                let names: Vec<String> = range.clone().map(|id| format!("Resource{id}")).collect();
                let events: Vec<_> = range
                    .zip(ids.iter().zip(&names))
                    .map(|(at, (id, name))| {
                        (
                            id.as_str(),
                            stack.as_str(),
                            name.as_str(),
                            "CREATE_COMPLETE",
                            at * 1000,
                        )
                    })
                    .collect();
                Ok(event_page(&events, (!later).then_some("provider-next")))
            });
            async { page }
        });
        let path = format!("/portal/me/deploy-logs?jobId={}", job.job_id);
        let mut ids = BTreeSet::new();
        let mut last = String::new();
        let mut token = String::new();
        for index in 0..8 {
            let page = format!("{path}&limit=37{token}");
            let body = stage.get(&teams[0], &page).await?;
            let entries = body["entries"].as_array().unwrap();
            assert!(entries.len() <= 37);
            for entry in entries {
                assert!(ids.insert(entry["id"].as_str().unwrap().to_owned()));
                last = entry["message"].as_str().unwrap().to_owned();
            }
            let next = body.get("nextToken").and_then(Value::as_str);
            assert_eq!(next.is_some(), index < 7);
            token = next
                .map(|next| format!("&nextToken={next}"))
                .unwrap_or_default();
        }
        assert_eq!(ids.len(), 258);
        assert!(last.contains("Resource257"));
        let requested = stage.simulator.made("DescribeStackEvents");
        let tokens: Vec<&str> = requested
            .iter()
            .map(|call| call.field("NextToken"))
            .collect();
        assert_eq!(tokens, ["", "", "", "", "", "", "", "provider-next"]);

        let refused = async |page: String| refusal(stage.get(&teams[0], &page).await).0;
        let forged = base64_url(&json!({ "jobId": job.job_id, "offset": 252 }).to_string());
        let answer = refused(format!("{path}&limit=37&nextToken={forged}")).await;
        assert_eq!(answer, (400, "invalid_next_token".into()));
        assert_eq!(
            refused(format!("{path}&limit=101")).await,
            (400, "invalid_limit".into())
        );
        Ok(())
    });
}

fn base64_url(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}
