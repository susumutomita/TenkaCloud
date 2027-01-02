//! Battles on the Simulator's guests: uptime scoring, disruptions and teardown.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{COMMAND_ROLE, Simulator};
use support::{Entrant, Stage, fault, platform, refusal, run};
use tenkacloud_core::engine::{AssertCurrent, ProbeOptions, RuntimeEngine, TerminalHandlers};
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_core::uptime::uptime_generation;
use tenkacloud_https::message::Response;

const ID: &str = "sample-server";
const TEAMS: [&str; 2] = ["alpha", "beta"];

fn output(job: &Job, key: &str) -> String {
    let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
    unit["outputs"][key].as_str().unwrap().to_owned()
}

async fn register(stage: &Stage, team: &Entrant, server: &Job) -> Result<()> {
    let host = output(server, "Ec2HostHint");
    for (slot, url) in [
        ("frontend", format!("http://{host}")),
        ("api", format!("http://{host}:8080")),
    ] {
        let path = format!("/portal/me/problems/{ID}/endpoints/{slot}");
        stage.post(team, &path, json!({ "url": url })).await?;
    }
    Ok(())
}

/// Marks the guest as having answered, as the first successful scoring pass does.
fn ready(stage: &Stage, job: &Job) {
    let (event, team) = (&job.event_id, &job.team_id);
    let mut state = stage.store.uptime_state(event, team, ID).unwrap();
    state.generation = Some(uptime_generation(job));
    state.ready_at = Some(stage.platform.now.get());
    stage
        .store
        .put_uptime_state(event, team, ID, &state)
        .unwrap();
}

#[test]
fn a_battle_is_offered_only_with_machines() {
    run(async {
        let offers = |stage: &Stage| {
            let catalog = stage.engine.catalog();
            catalog.iter().any(|problem| problem.problem_id == ID)
        };
        assert!(offers(&Stage::battle().await?));
        assert!(!offers(&Stage::plain().await?));
        Ok(())
    });
}

#[test]
fn a_registered_server_scores_every_minute_through_its_own_guest() {
    run(async {
        let stage = Stage::battle().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let alpha = &teams[0];
        let job = stage.job(alpha, ID);
        // Nothing scores before both addresses are registered.
        stage.host.uptime_tick().await?;
        assert!(stage.simulator.take().is_empty());

        register(&stage, alpha, &job).await?;
        for _ in 0..2 {
            stage.advance(60_000);
            stage.host.uptime_tick().await?;
        }
        assert_eq!(stage.team(alpha).score.0, 200.0);
        let calls = stage.simulator.take();
        // Every request to it concerns its own stack.
        let made: Vec<_> = calls
            .iter()
            .filter(|call| call.operation == "machine")
            .collect();
        assert!(!made.is_empty());
        for call in made {
            assert_eq!(call.field("region"), "ap-northeast-1");
            assert_eq!(call.field("stack"), output(&job, "StackName"));
        }

        stage.simulator.probe_status.set(503);
        stage.advance(60_000);
        stage.host.uptime_tick().await?;
        assert_eq!(stage.team(alpha).score.0, 100.0);

        // A Simulator that cannot answer is not a team's outage: that minute is not scored.
        stage.simulator.fail("machine");
        stage.advance(60_000);
        stage.host.uptime_tick().await?;
        assert_eq!(stage.team(alpha).score.0, 100.0);
        assert!(
            stage
                .platform
                .log
                .borrow()
                .iter()
                .any(|line| line.starts_with("Uptime tick for"))
        );
        stage.simulator.heal();
        assert_eq!(stage.team(&teams[1]).score.0, 0.0);
        Ok(())
    });
}

#[test]
fn a_probe_answers_only_for_its_own_server() {
    run(async {
        let stage = Stage::battle().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let [own, other] = [&teams[0], &teams[1]].map(|team| stage.job(team, ID));
        let probe = stage.engine.uptime_probe(&own)?.unwrap();
        let hosts = [output(&own, "Ec2HostHint"), output(&other, "Ec2HostHint")];
        for url in [format!("http://{}/", hosts[1]), "no address".to_owned()] {
            let result = probe.probe(&url, ProbeOptions::default()).await;
            assert!(!result.ok && result.fault.is_none(), "{url}");
        }
        // Only the status of an ordinary request can be asked for.
        stage.simulator.take();
        for options in [
            ProbeOptions {
                read_body: true,
                ..ProbeOptions::default()
            },
            ProbeOptions {
                post_body: Some("{}".into()),
                ..ProbeOptions::default()
            },
        ] {
            let url = format!("http://{}/", hosts[0]);
            assert!(!probe.probe(&url, options).await.ok);
        }
        assert!(stage.simulator.take().is_empty());
        for url in [
            format!("http://{}/", hosts[0]),
            format!("http://{}:8080/healthz", hosts[0]),
        ] {
            assert!(probe.probe(&url, ProbeOptions::default()).await.ok, "{url}");
        }
        assert!(stage.engine.requires_guest_readiness(&own)?);
        let paused = Job {
            status: JobStatus::Deleting,
            ..own
        };
        assert!(stage.engine.uptime_probe(&paused)?.is_none());
        Ok(())
    });
}

#[test]
fn teams_sharing_an_account_see_only_their_own_server() {
    run(async {
        let stage = Stage::battle().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let jobs = [&teams[0], &teams[1]].map(|team| stage.job(team, ID));
        for own in [0, 1] {
            let path = format!("/portal/me/problems/{ID}/endpoints");
            let endpoints = stage.get(&teams[own], &path).await?["endpoints"].clone();
            let host = output(&jobs[own], "Ec2HostHint");
            assert_eq!(endpoints[0]["scoringTarget"], format!("http://{host}"));
            assert_eq!(endpoints[1]["scoringTarget"], format!("http://{host}:8080"));
            // Showing the address registers nothing.
            assert_eq!(endpoints[0].get("effectiveUrl"), None);
        }
        let view = stage.get(&teams[0], "/portal/me").await?;
        let shown = &view["problems"][0];
        assert_eq!(shown["accessCapabilities"], json!(["cli-credentials"]));
        assert_eq!(shown["terminal"], true);
        let flag = json!({ "problemId": ID, "flag": "TC{guess}" });
        let refused = stage.post(&teams[0], "/portal/me/submit-flag", flag).await;
        assert_eq!(refusal(refused).0.0, 409);
        Ok(())
    });
}

#[derive(Default)]
struct Screen(RefCell<String>);

impl TerminalHandlers for Screen {
    fn on_data(&self, data: &str) {
        self.0.borrow_mut().push_str(data);
    }
    fn on_exit(&self, _code: Option<i32>) {}
}

#[test]
fn a_terminal_has_the_rights_of_its_own_team_only() {
    run(async {
        let stage = Stage::battle().await?;
        let (_, teams) = stage.play(&[ID, "sample-parameter"], &TEAMS).await?;
        let ticket = |id: &str| format!("/portal/me/problems/{id}/terminal-handoff");
        let refused = stage
            .post(&teams[0], &ticket("sample-parameter"), json!({}))
            .await;
        assert_eq!(refusal(refused).0, (404, "terminal_not_supported".into()));
        let issued = stage.post(&teams[0], &ticket(ID), json!({})).await?;
        let issued = issued["ticket"].as_str().unwrap().to_owned();
        let job = stage.job(&teams[0], ID);
        assert_eq!(stage.host.redeem_terminal(ID, &issued)?.job_id, job.job_id);

        stage.simulator.take();
        let screen = Rc::new(Screen::default());
        let current = || -> AssertCurrent { Rc::new(|| Ok(())) };
        let engine = &stage.engine;
        let shell = engine
            .open_terminal(&job, Rc::clone(&screen) as _, current())
            .await?;
        shell.write("whoami")?;
        assert_eq!(*screen.0.borrow(), "whoami");
        let opened = stage.simulator.take();
        let opened = opened.last().unwrap();
        assert_eq!(opened.operation, "terminal");
        assert_eq!(opened.field("instance"), output(&job, "InstanceId"));
        assert_eq!(opened.caller, output(&job, "ParticipantViewerRoleArn"));

        // The game can end while the shell starts.
        let asked = Cell::new(0);
        let ends = Rc::new(move || {
            asked.set(asked.get() + 1);
            if asked.get() > 1 {
                return Err(refuse(409, "The event ended."));
            }
            Ok(())
        });
        let refused = engine.open_terminal(&job, Rc::clone(&screen) as _, ends);
        assert!(refused.await.is_err());
        let study = stage.job(&teams[0], "sample-parameter");
        assert!(!engine.terminal_supported(&study)?);
        assert!(
            engine
                .open_terminal(&study, screen, current())
                .await
                .is_err()
        );
        Ok(())
    });
}

async fn fire(stage: &Stage, event: &str, team: &Entrant, request: &str) -> Result<()> {
    fire_one(stage, event, team, ("frontend-down", request)).await
}

async fn fire_one(
    stage: &Stage,
    event: &str,
    team: &Entrant,
    (disruption, request): (&str, &str),
) -> Result<()> {
    let body = json!({
        "disruptionId": disruption, "problemId": ID, "scope": "team",
        "targetTeamIds": [team.team_id], "requestId": request,
    });
    stage
        .admin("POST", &format!("/events/{event}/disruptions/fire"), body)
        .await?;
    Ok(())
}

async fn audit(stage: &Stage, event: &str) -> Value {
    let path = format!("/events/{event}/disruptions/audit");
    stage.admin("GET", &path, Value::Null).await.unwrap().body
}

#[test]
fn a_disruption_runs_and_reverts_with_the_command_role_only() {
    run(async {
        let stage = Stage::battle().await?;
        let (event, teams) = stage.play(&[ID], &TEAMS).await?;
        let job = stage.job(&teams[0], ID);
        ready(&stage, &job);
        // The answer to the first submission is lost; the command itself was accepted.
        let simulator = Rc::downgrade(&stage.simulator);
        stage.simulator.on(move |call| {
            let first = simulator.upgrade().unwrap().commands.borrow().is_empty();
            let lost = first && call.operation == "SendCommand";
            async move { lost.then(|| Err(tenkacloud_core::error::Fault::internal("timeout"))) }
        });
        fire(&stage, &event, &teams[0], "request-0001").await?;
        stage.disrupt().await?;
        assert!(stage.simulator.commands.borrow().is_empty());
        stage.simulator.heal();
        fire(&stage, &event, &teams[1], "request-0002")
            .await
            .unwrap_err();
        ready(&stage, &stage.job(&teams[1], ID));
        fire(&stage, &event, &teams[1], "request-0003").await?;
        stage.disrupt().await?;
        stage.disrupt().await?;
        let sent = stage.simulator.commands.borrow().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0]["InstanceIds"],
            json!([output(&stage.job(&teams[1], ID), "InstanceId")])
        );
        assert_eq!(
            sent[0]["Parameters"]["commands"],
            json!(["systemctl stop nginx || true"])
        );

        stage.advance(10 * 60_000);
        for _ in 0..3 {
            stage.disrupt().await?;
        }
        let commands = stage.simulator.commands.borrow().clone();
        let started = json!(["systemctl start nginx || true"]);
        assert!(
            commands
                .iter()
                .any(|command| command["Parameters"]["commands"] == started)
        );
        let sessions = stage.simulator.made("AssumeRole");
        assert!(
            sessions
                .iter()
                .all(|call| call.field("RoleArn") == COMMAND_ROLE)
        );
        assert!(
            audit(&stage, &event)
                .await
                .to_string()
                .contains("revert_command_completed")
        );
        Ok(())
    });
}

#[test]
fn a_disruption_can_take_points_off_every_minute_for_a_while() {
    run(async {
        let stage = Stage::battle().await?;
        let (event, teams) = stage.play(&[ID], &TEAMS).await?;
        let [alpha, beta] = &teams[..] else { panic!() };
        for team in &teams {
            register(&stage, team, &stage.job(team, ID)).await?;
        }
        let catalog = format!("/events/{event}/disruptions");
        let catalog = stage.admin("GET", &catalog, Value::Null).await?.body;
        let fine = &catalog["entries"][2]["disruption"];
        assert_eq!(fine["effect"]["points"], 30);
        assert!(fine.get("unavailableReason").is_none());
        // The points that the last minute gave to both teams.
        let scores = || [alpha, beta].map(|team| stage.team(team).score.0);
        let minute = async || -> Result<[f64; 2]> {
            let before = scores();
            stage.advance(60_000);
            stage.host.uptime_tick().await?;
            let after = scores();
            Ok([after[0] - before[0], after[1] - before[1]])
        };
        assert_eq!(minute().await?, [100.0, 100.0]);

        // It needs no command, and firing it twice takes its points once.
        stage.simulator.take();
        fire_one(&stage, &event, alpha, ("fine", "request-0001")).await?;
        fire_one(&stage, &event, alpha, ("fine", "request-0002")).await?;
        stage.disrupt().await?;
        assert!(stage.simulator.take().is_empty());
        let shown = audit(&stage, &event).await;
        let shown = &shown["items"][0]["executions"][0];
        assert_eq!(shown["status"], "penalty_applied");
        let reason = shown["reason"].as_str().unwrap();
        assert!(reason.contains("30 points less"), "{reason}");
        // A command that was never sent did nothing, so it costs nothing.
        stage.simulator.fail("AssumeRole");
        fire_one(&stage, &event, beta, ("costly-outage", "request-0003")).await?;
        stage.disrupt().await?;
        stage.simulator.heal();
        assert_eq!(minute().await?, [70.0, 100.0]);

        // One with a command costs its own points besides.
        fire_one(&stage, &event, alpha, ("costly-outage", "request-0004")).await?;
        stage.disrupt().await?;
        assert_eq!(stage.simulator.commands.borrow().len(), 1);
        assert_eq!(minute().await?, [63.0, 100.0]);
        // The first penalty has ended, and then the other one.
        assert_eq!(minute().await?, [93.0, 100.0]);
        assert_eq!(minute().await?, [100.0, 100.0]);

        // One that is still being sent costs nothing yet, and nothing at all once it is refused.
        stage.simulator.take();
        let release = Rc::new(tokio::sync::Notify::new());
        let held = Rc::clone(&release);
        stage.simulator.on(move |call| {
            let (send, held) = (call.operation == "SendCommand", Rc::clone(&held));
            async move {
                if !send {
                    return None;
                }
                held.notified().await;
                let refused = json!({ "__type": "AccessDeniedException", "message": "No." });
                Some(Ok(Response::new(400, refused.to_string())))
            }
        });
        fire_one(&stage, &event, beta, ("costly-outage", "request-0005")).await?;
        stage.host.disruption_tick()?;
        while stage.simulator.made("SendCommand").is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(minute().await?, [100.0, 100.0]);
        release.notify_waiters();
        stage.host.drain().await?;
        stage.simulator.heal();
        let refused = &audit(&stage, &event).await["items"][0]["executions"][0];
        assert_eq!(refused["status"], "failed");
        assert_eq!(refused["reason"], "SSM refused the command: No.");

        // Its own condition fires it for everybody.
        let due = stage.job(beta, ID).deployed_at.unwrap() + 90 * 60_000;
        stage.advance(due - stage.platform.now.get());
        stage.disrupt().await?;
        assert_eq!(minute().await?, [70.0, 70.0]);
        // Its service answered all the time, which is what the history tells.
        let entry = &stage.team(beta).score_events[0];
        assert_eq!((entry.source.as_str(), entry.points.0), ("uptime", 70.0));
        let attacks = format!("/portal/me/battle-attacks?jobId={}", entry.job_id);
        assert_eq!(stage.get(beta, &attacks).await?["events"], json!([]));

        // One that does not answer loses both.
        stage.simulator.probe_status.set(503);
        assert_eq!(minute().await?, [-130.0, -130.0]);
        Ok(())
    });
}

// From here on it is TenkaCloudSimulator, which has its machines in a process of its own.

#[test]
fn a_simulator_says_itself_whether_it_has_machines() {
    run(async {
        let offers = |stage: &Stage| {
            let catalog = stage.engine.catalog();
            catalog.iter().any(|problem| problem.problem_id == ID)
        };
        assert!(offers(&Stage::runtime().await?));
        // Protocol 2 requires an owned clock this host does not implement.
        for (field, value) in [("configured", json!(false)), ("protocolVersion", json!(2))] {
            let platform = platform();
            let simulator = Simulator::with_runtime(platform.clone());
            simulator.runtime.borrow_mut().as_mut().unwrap()[field] = value;
            assert!(!offers(&Stage::start(simulator, platform).await?));
        }
        // A failed check is an error, never a Simulator without machines.
        let platform = platform();
        let simulator = Simulator::with_runtime(platform.clone());
        simulator.on(|call| {
            let failed = call.operation == "availability";
            async move { failed.then(|| Ok(Response::new(500, "secret detail"))) }
        });
        assert_eq!(
            fault(Stage::start(simulator, platform).await),
            "Simulator Battle availability check failed (HTTP 500)."
        );
        Ok(())
    });
}

#[test]
fn a_simulator_of_its_own_answers_for_the_server_of_each_job() {
    run(async {
        let stage = Stage::runtime().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let alpha = &teams[0];
        let job = stage.job(alpha, ID);
        register(&stage, alpha, &job).await?;
        stage.advance(60_000);
        stage.host.uptime_tick().await?;
        assert_eq!(stage.team(alpha).score.0, 100.0);
        let calls = stage.simulator.take();
        let mut resolved = calls.iter().filter(|call| call.operation == "resolve");
        let owner = &resolved.next().unwrap().body["owner"];
        assert_eq!(owner["jobId"], job.job_id);
        assert_eq!(owner["teamId"], job.team_id);
        assert_eq!(owner["instanceId"], output(&job, "InstanceId"));
        assert_eq!(owner["unitHash"], sha256_hex(job.unit.as_deref().unwrap()));
        let mut started = calls
            .iter()
            .filter(|call| call.operation.ends_with("/start"));
        let deadline = &started.next().unwrap().body["deadline"];
        assert_eq!(deadline["domain"], "fixture-clock");

        stage.simulator.probe_status.set(503);
        stage.advance(60_000);
        stage.host.uptime_tick().await?;
        assert_eq!(stage.team(alpha).score.0, 0.0);
        // A Simulator that cannot answer is not a team's outage: that minute is not scored.
        stage.simulator.fail("probes/frontend/start");
        stage.advance(60_000);
        stage.host.uptime_tick().await?;
        assert_eq!(stage.team(alpha).score.0, 0.0);
        stage.simulator.heal();
        stage.simulator.take();

        // Another address is never asked, not even through the Simulator.
        let probe = stage.engine.uptime_probe(&job)?.unwrap();
        let other = output(&stage.job(&teams[1], ID), "Ec2HostHint");
        for url in [format!("http://{other}/"), "http://127.0.0.1/".to_owned()] {
            let result = probe.probe(&url, ProbeOptions::default()).await;
            assert!(!result.ok && result.fault.is_none(), "{url}");
        }
        assert!(stage.simulator.take().is_empty());
        Ok(())
    });
}

#[test]
fn its_console_opens_only_the_teams_own_server() {
    run(async {
        let stage = Stage::runtime().await?;
        let (_, teams) = stage.play(&[ID], &TEAMS).await?;
        let jobs = [&teams[0], &teams[1]].map(|team| stage.job(team, ID));
        let console = |job: &Job| format!("/portal/me/console-signin-url?jobId={}", job.job_id);
        stage.simulator.take();
        for (own, other) in [(0, 1), (1, 0)] {
            let foreign = stage.get(&teams[own], &console(&jobs[other])).await;
            assert_eq!(refusal(foreign).0, (403, "unauthorized".into()));
            assert!(stage.simulator.take().is_empty());
            stage.get(&teams[own], &console(&jobs[own])).await?;
            let calls = stage.simulator.take();
            let handoff = calls.last().unwrap();
            assert_eq!(handoff.body["InstanceId"], output(&jobs[own], "InstanceId"));
        }
        let view = stage.get(&teams[0], "/portal/me").await?;
        let shown = &view["problems"][0];
        assert_eq!(
            shown["accessCapabilities"],
            json!(["console", "cli-credentials"])
        );
        // The console is the one way in, as on AWS. The page of the problem has none of its own.
        assert_eq!(shown.get("terminal"), None);
        let outputs = shown["stackOutputs"].as_object().unwrap();
        assert!(!outputs.contains_key("SsmStartSessionCommand"));
        let ticket = format!("/portal/me/problems/{ID}/terminal-handoff");
        let refused = stage.post(&teams[0], &ticket, json!({})).await;
        assert_eq!(refusal(refused).0, (404, "terminal_not_supported".into()));
        Ok(())
    });
}

#[test]
fn its_probes_end_before_the_stack_is_deleted() {
    run(async {
        for sealable in [true, false] {
            let stage = Stage::runtime().await?;
            let (event, teams) = stage.play(&[ID], &TEAMS).await?;
            let job = stage.job(&teams[0], ID);
            if !sealable {
                stage.simulator.on(|call| {
                    let failed = call.operation == "seal";
                    async move { failed.then(|| Ok(Response::new(500, ""))) }
                });
            }
            let path = format!("/events/{event}/deployments/{}", job.job_id);
            stage.admin("DELETE", &path, Value::Null).await?;
            stage.host.drain().await?;
            let calls = stage.simulator.take();
            let at = |operation: &str| calls.iter().position(|call| call.operation == operation);
            assert!(at("seal").unwrap() < at("DeleteStack").unwrap());
            let sealed = calls.iter().filter(|call| call.operation == "seal");
            let owners: Vec<_> = sealed
                .map(|call| call.body["owner"]["jobId"].clone())
                .collect();
            assert_eq!(owners, [json!(job.job_id)]);
            // The deletion releases the machine even when the seal was refused.
            assert_eq!(stage.job(&teams[0], ID).status, JobStatus::Deleted);
            assert_eq!(stage.job(&teams[1], ID).status, JobStatus::Complete);
            let log = stage.platform.log.borrow();
            let logged = log.iter().any(|line| line.contains("could not be ended"));
            assert_eq!(logged, !sealable);
        }
        Ok(())
    });
}
