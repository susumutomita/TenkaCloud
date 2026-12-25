//! Disruptions in a competitor's own account that change the team's stack or run one of its functions.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use serde_json::{Value, json};
use support::simulator::{COMPETITOR, Call, REGION, Stack, failure};
use support::{Entrant, Stage, refusal, run};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::JobStatus;

const BATTLE: &str = "hello-world-battle";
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
            self.stage.host.disruption_tick().await?;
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
