//! Disruptions in a competitor's own account that change the team's stack or run one of its functions.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{COMPETITOR, Call, REGION, Stack, failure};
use support::{Entrant, Stage, refusal, run};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::JobStatus;

const BATTLE: &str = "sample-server";
const REVERTED: &str = "revert_command_completed";

struct Drill {
    stage: Stage,
    event: String,
    teams: Vec<Entrant>,
}

impl Drill {
    async fn open() -> Result<Self> {
        let stage = Stage::amazon().await?;
        let (event, teams) = stage.play(&[BATTLE], &["red", "blue"]).await?;
        stage.simulator.take();
        Ok(Self {
            stage,
            event,
            teams,
        })
    }
    async fn fire(&self, disruption: &str, request: &str) -> Result<()> {
        let body = json!({
            "disruptionId": disruption, "problemId": BATTLE, "scope": "team",
            "targetTeamIds": [self.teams[0].team_id], "requestId": request,
        });
        let path = format!("/events/{}/disruptions/fire", self.event);
        self.stage.admin("POST", &path, body).await?;
        self.ticks(1).await
    }
    async fn ticks(&self, count: usize) -> Result<()> {
        for _ in 0..count {
            self.stage.disrupt().await?;
        }
        Ok(())
    }
    /// What became of a request, and why.
    async fn state(&self, request: &str) -> (String, String) {
        let path = format!("/events/{}/disruptions/audit", self.event);
        let audit = self.stage.admin("GET", &path, Value::Null).await.unwrap();
        let items = audit.body["items"].as_array().unwrap();
        let item = items.iter().find(|item| item["requestId"] == request);
        let execution = &item.unwrap()["executions"][0];
        let text = |key: &str| execution[key].as_str().unwrap_or("").to_owned();
        (text("status"), text("reason"))
    }
    /// The parameters that the stacks of both teams have.
    fn prefixes(&self) -> Vec<String> {
        let stacks = self.stage.simulator.exercises().into_iter();
        stacks
            .map(|stack| stack.parameters["NamePrefix"].clone())
            .collect()
    }
    fn red(&self) -> Stack {
        let job = self.stage.job(&self.teams[0], BATTLE);
        let own = |stack: &Stack| stack.tags.iter().any(|(_, value)| *value == job.job_id);
        self.stage
            .simulator
            .exercises()
            .into_iter()
            .find(own)
            .unwrap()
    }
}

fn policy(call: &Call) -> Value {
    serde_json::from_str(call.field("Policy")).unwrap()
}

#[test]
fn a_stack_update_changes_what_it_names_and_takes_it_back() {
    run(async {
        let drill = Drill::open().await?;
        let (before, others) = (drill.red(), drill.prefixes().len());
        assert_eq!(others, 2);
        drill.fire("shrink", "request-0001").await?;
        let session = drill.stage.simulator.made("AssumeRole").remove(0);
        let statements = policy(&session)["Statement"].take();
        assert_eq!(statements[0]["Resource"], before.id);
        let through = json!({
            "ForAnyValue:StringEquals": { "aws:CalledVia": "cloudformation.amazonaws.com" },
        });
        assert_eq!(statements[1]["Condition"], through);
        let update = drill.stage.simulator.made("UpdateStack").remove(0);
        assert_eq!(update.field("StackName"), before.id);
        assert_eq!(update.field("UsePreviousTemplate"), "true");

        // Every other parameter is what it was, and so is the other team's stack.
        let now = drill.red();
        assert_eq!(now.parameters["NamePrefix"], "small");
        assert_eq!(
            now.parameters["ExternalId"],
            before.parameters["ExternalId"]
        );
        assert_eq!(
            drill
                .prefixes()
                .iter()
                .filter(|each| *each == "small")
                .count(),
            1
        );

        // Nothing else may touch this stack until it is back.
        drill.fire("frontend-down", "request-0002").await?;
        assert_eq!(drill.state("request-0002").await.0, "skipped");
        assert!(drill.stage.simulator.commands.borrow().is_empty());

        drill.ticks(3).await?;
        drill.stage.advance(61_000);
        drill.ticks(4).await?;
        assert_eq!(drill.red().parameters["NamePrefix"], "large");
        assert_eq!(
            drill.red().parameters["ExternalId"],
            before.parameters["ExternalId"]
        );
        assert_eq!(drill.state("request-0001").await.0, REVERTED);

        // An updated stack is still the team's, for a new process as well as for its removal.
        let job = drill.stage.job(&drill.teams[0], BATTLE);
        tenkacloud_core::engine::RuntimeEngine::recover(&*drill.stage.engine, &job).await?;
        drill.stage.remove(&drill.event).await?;
        assert_eq!(drill.stage.simulator.statuses(), ["DELETE_COMPLETE"; 2]);
        Ok(())
    });
}

#[test]
fn a_stack_update_that_got_lost_or_rolled_back_is_found_and_taken_back() {
    run(async {
        let drill = Drill::open().await?;
        // The update began, but its acknowledgement never arrived.
        drill.stage.simulator.fail("UpdateStack");
        drill.fire("shrink", "request-0001").await?;
        drill.stage.simulator.heal();
        assert_eq!(drill.state("request-0001").await.0, "inject_unknown");
        let sent = drill.stage.simulator.made("UpdateStack");
        let tokens: Vec<&str> = sent
            .iter()
            .map(|each| each.field("ClientRequestToken"))
            .collect();
        assert!(tokens.len() > 1 && tokens.iter().all(|token| *token == tokens[0]));
        // Meanwhile it failed on the way, and CloudFormation itself took it back.
        let (own, token) = (drill.red().id, tokens[0].to_owned());
        drill.stage.simulator.edit(|stack| {
            if stack.id == own {
                stack.status = "UPDATE_ROLLBACK_COMPLETE".to_owned();
                stack.updates.push((token.clone(), stack.status.clone()));
                stack.parameters.insert("NamePrefix".into(), "large".into());
            }
        });
        drill.ticks(4).await?;
        // There was nothing left to take back, which CloudFormation confirmed.
        assert_eq!(drill.state("request-0001").await.0, REVERTED);
        assert_eq!(drill.red().parameters["NamePrefix"], "large");
        Ok(())
    });
}

#[test]
fn a_stack_update_that_is_refused_or_changes_nothing_is_no_disruption() {
    run(async {
        let drill = Drill::open().await?;
        drill.stage.simulator.on(|call| {
            let update = call.operation == "UpdateStack";
            async move { update.then(|| Ok(failure(400, "InsufficientCapabilitiesException", "no"))) }
        });
        drill.fire("shrink", "request-0001").await?;
        let (status, reason) = drill.state("request-0001").await;
        assert_eq!(status, "failed");
        assert_eq!(reason, "CloudFormation refused the update: no");
        drill.stage.simulator.heal();
        drill.stage.simulator.edit(|stack| {
            stack.parameters.insert("NamePrefix".into(), "small".into());
        });
        drill.fire("shrink", "request-0002").await?;
        let (status, reason) = drill.state("request-0002").await;
        assert_eq!(status, "failed");
        assert!(reason.contains("already has these parameters"));
        // A parameter that the stack lost with its template cannot be changed either.
        drill.stage.simulator.edit(|stack| stack.parameters.clear());
        drill.fire("shrink", "request-0003").await?;
        let (_, reason) = drill.state("request-0003").await;
        assert!(reason.contains("no parameter NamePrefix"));
        Ok(())
    });
}

#[test]
fn a_function_runs_once_and_is_asked_to_undo_what_it_did() {
    run(async {
        let drill = Drill::open().await?;
        drill.fire("errors", "request-0001").await?;
        let name = format!("{}-breaker", drill.red().name);
        let calls = drill.stage.simulator.take();
        let allowed = &policy(&calls[0])["Statement"][0];
        assert_eq!(
            allowed["Resource"],
            format!("arn:aws:lambda:{REGION}:{COMPETITOR}:function:{name}")
        );
        let invoked = calls.iter().find(|call| call.operation == "POST function");
        let invoked = invoked.unwrap();
        assert_eq!(
            invoked.origin,
            format!("https://lambda.{REGION}.amazonaws.com")
        );
        assert_eq!(invoked.field("function"), format!("{name}/invocations"));
        drill.ticks(1).await?;
        drill.stage.advance(61_000);
        drill.ticks(2).await?;
        let invocations = drill.stage.simulator.invocations.borrow().clone();
        assert_eq!(
            invocations,
            [
                json!({ "errors": "40", "fails": false }),
                json!({ "errors": "0" })
            ]
        );
        assert_eq!(drill.state("request-0001").await.0, REVERTED);
        Ok(())
    });
}

#[test]
fn a_function_that_failed_or_was_not_seen_ending_is_undone_at_once() {
    run(async {
        let drill = Drill::open().await?;
        drill.fire("crash", "request-0001").await?;
        drill.ticks(3).await?;
        assert_eq!(drill.state("request-0001").await.0, REVERTED);
        assert_eq!(drill.stage.simulator.invocations.borrow().len(), 2);

        // Its answer is lost. Until it must have ended, nothing overtakes it.
        drill.stage.simulator.invocations.borrow_mut().clear();
        drill.stage.simulator.fail("POST function");
        drill.fire("errors", "request-0002").await?;
        drill.stage.simulator.heal();
        drill.ticks(2).await?;
        assert_eq!(drill.state("request-0002").await.0, "inject_unknown");
        assert!(drill.stage.simulator.invocations.borrow().is_empty());
        drill.stage.advance(91_000);
        drill.ticks(4).await?;
        assert_eq!(drill.stage.simulator.invocations.borrow().len(), 1);
        assert_eq!(drill.state("request-0002").await.0, REVERTED);
        Ok(())
    });
}

#[test]
fn a_function_that_may_run_long_or_refuses_is_not_a_disruption() {
    run(async {
        let drill = Drill::open().await?;
        drill.stage.simulator.function_seconds.set(60);
        drill.fire("errors", "request-0001").await?;
        let (status, reason) = drill.state("request-0001").await;
        assert_eq!(status, "failed");
        assert!(reason.contains("may run for 60 seconds"), "{reason}");
        drill.stage.simulator.function_seconds.set(3);
        drill.stage.simulator.on(|call| {
            let invoke = call.operation == "POST function";
            async move {
                invoke.then(|| {
                    let busy = json!({ "Reason": "ConcurrentInvocationLimitExceeded" });
                    Ok(tenkacloud_https::message::Response::new(
                        429,
                        busy.to_string(),
                    ))
                })
            }
        });
        drill.fire("errors", "request-0002").await?;
        assert_eq!(drill.state("request-0002").await.0, "failed");
        assert!(drill.stage.simulator.invocations.borrow().is_empty());
        Ok(())
    });
}

#[test]
fn a_revert_that_was_not_taken_is_sent_until_it_is() {
    run(async {
        let drill = Drill::open().await?;
        let simulator = &drill.stage.simulator;
        for (disruption, request) in [
            ("errors", "request-0001"),
            ("shrink", "request-0002"),
            ("frontend-down", "request-0003"),
        ] {
            drill.fire(disruption, request).await?;
            drill.ticks(2).await?;
            // The role allows nothing for a while, so nothing is sent.
            simulator.on(|call| {
                let refused = call.operation == "AssumeRole";
                async move { refused.then(|| Ok(failure(403, "AccessDenied", "No."))) }
            });
            drill.stage.advance(10 * 60_000);
            drill.ticks(1).await?;
            let (status, reason) = drill.state(request).await;
            assert_eq!(status, "recovery_required", "{disruption}");
            assert!(reason.contains("does not permit"), "{reason}");
            simulator.heal();
            drill.ticks(1).await?;
            assert_eq!(drill.state(request).await.0, "recovery_required");
            drill.stage.advance(60_000);
            drill.ticks(2).await?;
            assert_eq!(drill.state(request).await.0, REVERTED, "{disruption}");
        }
        assert_eq!(drill.red().parameters["NamePrefix"], "large");
        assert_eq!(simulator.invocations.borrow().len(), 2);
        assert_eq!(simulator.commands.borrow().len(), 2);
        Ok(())
    });
}

#[test]
fn a_submission_that_never_arrived_is_not_waited_for_forever() {
    run(async {
        let drill = Drill::open().await?;
        let simulator = &drill.stage.simulator;
        for (disruption, operation, requests) in [
            ("errors", "POST function", ["request-0001", "request-0002"]),
            ("shrink", "UpdateStack", ["request-0003", "request-0004"]),
            (
                "frontend-down",
                "SendCommand",
                ["request-0005", "request-0006"],
            ),
        ] {
            // First what takes it back does not arrive, then the disruption itself does not.
            drill.fire(disruption, requests[0]).await?;
            drill.ticks(2).await?;
            simulator.fail(operation);
            drill.stage.advance(10 * 60_000);
            drill.ticks(1).await?;
            simulator.heal();
            drill.ticks(1).await?;
            assert_eq!(drill.state(requests[0]).await.0, "recovery_required");
            drill.stage.advance(121_000);
            drill.ticks(3).await?;
            assert_eq!(drill.state(requests[0]).await.0, REVERTED, "{disruption}");

            simulator.fail(operation);
            drill.fire(disruption, requests[1]).await?;
            simulator.heal();
            drill.ticks(1).await?;
            assert_eq!(drill.state(requests[1]).await.0, "inject_unknown");
            drill.stage.advance(121_000);
            drill.ticks(3).await?;
            assert_eq!(drill.state(requests[1]).await.0, REVERTED, "{disruption}");
        }
        Ok(())
    });
}

#[test]
fn a_refusal_after_a_lost_answer_proves_nothing() {
    run(async {
        let drill = Drill::open().await?;
        let simulator = Rc::downgrade(&drill.stage.simulator);
        let (own, first) = (drill.red().id, Cell::new(true));
        drill.stage.simulator.on(move |call| {
            let update = call.operation == "UpdateStack";
            let lost = update && first.replace(first.get() && !update);
            if lost {
                let token = call.field("ClientRequestToken").to_owned();
                simulator.upgrade().unwrap().edit(|stack| {
                    if stack.id == own {
                        stack
                            .updates
                            .push((token.clone(), "UPDATE_COMPLETE".to_owned()));
                        stack.parameters.insert("NamePrefix".into(), "small".into());
                    }
                });
            }
            async move {
                match (update, lost) {
                    (_, true) => Some(Err(Fault::internal("timeout"))),
                    (true, _) => Some(Ok(failure(400, "Throttling", "Rate exceeded"))),
                    _ => None,
                }
            }
        });
        drill.fire("shrink", "request-0001").await?;
        drill.stage.simulator.heal();
        assert_eq!(drill.red().parameters["NamePrefix"], "small");
        drill.ticks(1).await?;
        drill.stage.advance(61_000);
        drill.ticks(3).await?;
        assert_eq!(drill.state("request-0001").await.0, REVERTED);
        assert_eq!(drill.red().parameters["NamePrefix"], "large");
        Ok(())
    });
}

#[test]
fn what_was_done_to_a_replaced_environment_blocks_nothing() {
    run(async {
        let drill = Drill::open().await?;
        drill.fire("errors", "request-0001").await?;
        // A function has the same name in every stack of the environment.
        let mut job = drill.stage.job(&drill.teams[0], BATTLE);
        job.deployed_at = job.deployed_at.map(|at| at + 1);
        drill.stage.store.put_job(&job)?;
        drill.fire("errors", "request-0002").await?;
        drill.ticks(1).await?;
        drill.stage.advance(61_000);
        drill.ticks(2).await?;
        assert_eq!(drill.state("request-0002").await.0, REVERTED);
        assert_eq!(drill.state("request-0001").await.0, "recovery_required");
        // Nobody looks after the first one any more.
        assert!(!drill.stage.host.waiting()?);
        Ok(())
    });
}

#[test]
fn what_was_done_in_an_event_that_is_gone_blocks_nothing_in_the_next_one() {
    run(async {
        // The template names the function, so that every stack of it in this account has the same.
        let name_function = |drill: &Drill| {
            let job = drill.stage.job(&drill.teams[0], BATTLE);
            let job = drill.stage.edit_unit(&job, |unit| {
                unit["outputs"]["BreakerName"] = "breaker".into();
            });
            drill.stage.store.put_job(&job)
        };
        let mut drill = Drill::open().await?;
        name_function(&drill)?;
        drill.fire("errors", "request-0001").await?;
        assert_eq!(drill.state("request-0001").await.0, "revert_due");
        drill.stage.remove(&drill.event).await?;

        let (event, teams) = drill.stage.create(&[BATTLE], &["red"]).await?;
        (drill.event, drill.teams) = (event, teams);
        drill.stage.deploy(&drill.event).await?;
        drill.stage.begin(&drill.event).await?;
        name_function(&drill)?;
        drill.fire("errors", "request-0002").await?;
        assert_eq!(drill.state("request-0002").await.0, "revert_due");
        // While one is under way, another one leaves the function alone.
        drill.fire("errors", "request-0003").await?;
        assert_eq!(drill.state("request-0003").await.0, "skipped");
        Ok(())
    });
}

#[test]
fn a_condition_whose_target_is_missing_stops_no_scoring() {
    run(async {
        let drill = Drill::open().await?;
        drill.stage.advance(200 * 60_000);
        drill.ticks(1).await?;
        let path = format!("/events/{}/disruptions/audit", drill.event);
        let audit = drill.stage.admin("GET", &path, Value::Null).await?.body;
        let items = audit["items"].as_array().unwrap();
        let aimless: Vec<_> = items
            .iter()
            .filter(|item| item["disruptionId"] == "aimless")
            .collect();
        assert_eq!(aimless.len(), 2);
        for item in aimless {
            let [shown] = &item["executions"].as_array().unwrap()[..] else {
                panic!("one failure for one team: {item}")
            };
            assert_eq!(shown["status"], "failed");
            assert_eq!(item["targetTeamIds"], json!([shown["teamId"]]));
            assert!(shown["reason"].as_str().unwrap().contains("NoSuchOutput"));
        }
        // It is told once.
        drill.ticks(2).await?;
        let again = drill.stage.admin("GET", &path, Value::Null).await?.body;
        assert_eq!(again["items"].as_array().unwrap().len(), items.len());
        Ok(())
    });
}

#[test]
fn a_condition_counts_its_minutes_from_the_start_of_the_event() {
    run(async {
        let stage = Stage::amazon().await?;
        stage.account().await?;
        let (event, _) = stage.create(&[BATTLE], &["red"]).await?;
        // The environments were ready hours before.
        stage.deploy(&event).await?;
        stage.advance(5 * 60 * 60_000);
        stage.begin(&event).await?;
        let fired = async || -> Result<usize> {
            stage.disrupt().await?;
            let path = format!("/events/{event}/disruptions/audit");
            let audit = stage.admin("GET", &path, Value::Null).await?;
            Ok(audit.body["items"].as_array().unwrap().len())
        };
        assert_eq!(fired().await?, 0);
        stage.advance(90 * 60_000);
        assert_eq!(fired().await?, 1);
        Ok(())
    });
}

#[test]
fn a_team_whose_account_does_not_answer_holds_up_no_other() {
    run(async {
        let drill = Drill::open().await?;
        let release = Rc::new(tokio::sync::Notify::new());
        let (own, held) = (drill.red().name, Rc::clone(&release));
        drill.stage.simulator.on(move |call| {
            let slow = call.operation == "POST function" && call.field("function").contains(&own);
            let held = Rc::clone(&held);
            async move {
                if slow {
                    held.notified().await;
                }
                None
            }
        });
        let host = &drill.stage.host;
        let path = format!("/events/{}/disruptions/fire", drill.event);
        let fire = async |team: usize, request: &str| {
            let body = json!({
                "disruptionId": "errors", "problemId": BATTLE, "scope": "team",
                "targetTeamIds": [drill.teams[team].team_id], "requestId": request,
            });
            drill.stage.admin("POST", &path, body).await?;
            host.disruption_tick()?;
            for _ in 0..200 {
                tokio::task::yield_now().await;
            }
            Ok::<_, Fault>(drill.state(request).await.0)
        };
        assert_eq!(fire(0, "request-0001").await?, "injecting");
        assert_eq!(fire(1, "request-0002").await?, "inject_pending");
        assert!(host.attending());
        release.notify_waiters();
        host.drain().await?;
        assert_eq!(drill.state("request-0001").await.0, "inject_pending");
        Ok(())
    });
}

#[test]
fn a_simulator_that_only_runs_commands_says_so_beforehand() {
    run(async {
        let stage = Stage::battle().await?;
        let (event, teams) = stage.play(&[BATTLE], &["red"]).await?;
        let path = format!("/events/{event}/disruptions");
        let catalog = stage.admin("GET", &path, Value::Null).await?.body;
        let entries = catalog["entries"].as_array().unwrap();
        let reason = |id: &str| {
            let entry = entries.iter().find(|entry| entry["disruption"]["id"] == id);
            entry.unwrap()["disruption"]["unavailableReason"].clone()
        };
        assert_eq!(reason("shrink"), "unsupported_action");
        assert_eq!(reason("errors"), "unsupported_action");
        assert_eq!(reason("frontend-down"), Value::Null);
        let body = json!({
            "disruptionId": "shrink", "problemId": BATTLE, "scope": "team",
            "targetTeamIds": [teams[0].team_id], "requestId": "request-0001",
        });
        let fired = stage.admin("POST", &format!("{path}/fire"), body).await;
        assert_eq!(refusal(fired).0.1, "unsupported_action");
        assert_eq!(stage.job(&teams[0], BATTLE).status, JobStatus::Complete);
        Ok(())
    });
}
