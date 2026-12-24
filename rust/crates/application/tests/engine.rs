//! An application from its folder to its last process, with a simulator that it starts itself.

mod support;

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use support::Fixture;
use tenkacloud_core::engine::{Applications, DeploymentLogOptions};
use tenkacloud_core::model::Runtime;
use tenkacloud_docker::Uncontained;
use tokio::task::LocalSet;

/// Not a test: the fixture runs this program again as the simulator.
#[tokio::test]
async fn serves_as_the_simulator() {
    support::simulator().await;
}

fn options(limit: usize) -> DeploymentLogOptions {
    DeploymentLogOptions {
        limit,
        next_token: None,
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn an_application_folder_becomes_a_judged_problem_with_every_stack() {
    let fixture = Fixture::new(12);
    let host = fixture.host().unwrap();
    assert_eq!(host.problem.problem_id, "order-desk");
    assert_eq!(host.problem.runtime(), Runtime::Application);
    let shown = host.problem.organizer_metadata.as_ref().unwrap();
    assert_eq!(shown["name"], "Order Desk");
    assert!(
        shown
            .get("scoring")
            .is_none_or(|scoring| scoring.get("answer").is_none())
    );
    let described = host.lines();
    assert!(
        described.contains("start command: make local (Makefile); CDK: infrastructure/cdk.json")
    );
    assert!(described.contains("Created its problem in"), "{described}");

    let tasks = LocalSet::new();
    tasks
        .run_until(async {
            let mut job = host.job("one");
            let progress = async {
                loop {
                    let progress = host.engine.progress(&host.job("one"));
                    if progress.is_some_and(|line| line.starts_with("1 / 12 stacks. ")) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            };
            let (started, ()) = tokio::join!(host.start(&mut job), progress);
            started.unwrap();
            assert!(host.engine.progress(&job).is_none());
            // The simulator's own browser command: nobody has to look for an address.
            let access = host.engine.access(&job).unwrap();
            let browser = fixture.application.join("run/sdk/open-browser");
            assert_eq!(
                access.values().collect::<Vec<_>>(),
                [&browser.to_string_lossy()]
            );

            let log = host
                .engine
                .deployment_logs(&job, &options(100))
                .await
                .unwrap();
            assert_eq!(log["entries"].as_array().unwrap().len(), 12);
            let page = host
                .engine
                .deployment_logs(&job, &options(5))
                .await
                .unwrap();
            assert_eq!(page["entries"].as_array().unwrap().len(), 5);
            let wrong = DeploymentLogOptions {
                limit: 5,
                next_token: Some("elsewhere".into()),
            };
            let refused = host.engine.deployment_logs(&job, &wrong).await.unwrap_err();
            assert_eq!(refused.host_error().unwrap().kind, "invalid_next_token");

            let correct = async |answer: &str| {
                let verdict = host.engine.verify(&job, answer, None).await.unwrap();
                verdict.correct
            };
            assert!(!correct("desk-part-99").await);
            // The answer is data for the check, never a shell command.
            assert!(!correct("$(touch owned)").await);
            assert!(correct("desk-part-12").await);
            assert!(!fixture.draft().join("owned").exists());

            host.engine.stop(&job).await.unwrap();
            assert!(host.engine.access(&job).is_none());
            let after = host
                .engine
                .verify(&job, "desk-part-1", None)
                .await
                .unwrap_err();
            assert_eq!(after.host_error().unwrap().kind, "not_running");
        })
        .await;
    assert_eq!(read(&fixture.application.join("ended.log")), "stopped\n");
    assert!(!fixture.data.join("application-runs/one").exists());
    assert!(
        !host.lines().contains("ended by itself"),
        "{}",
        host.lines()
    );
}

#[tokio::test]
async fn a_host_that_restarts_finds_the_running_application() {
    #[expect(unsafe_code, reason = "as for a host that runs in the background")]
    // SAFETY: no handler is installed.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    let fixture = Fixture::new(1);
    let mut job = {
        let first = fixture.host().unwrap();
        let mut job = first.job("one");
        LocalSet::new()
            .run_until(async { first.start(&mut job).await.unwrap() })
            .await;
        job
    };
    let second = fixture.host().unwrap();
    LocalSet::new()
        .run_until(async {
            second.engine.recover(&job).await.unwrap();
            assert!(
                second
                    .engine
                    .verify(&job, "desk-part-1", None)
                    .await
                    .unwrap()
                    .correct
            );
            second.engine.stop(&job).await.unwrap();
            assert_eq!(read(&fixture.application.join("ended.log")), "stopped\n");
            let lost = second.engine.recover(&job).await.unwrap_err();
            assert!(lost.to_string().contains("does not run any more"));

            // Whatever ends the application, the team stops seeing it.
            second.start(&mut job).await.unwrap();
            let pid = read(&fixture.data.join("application-runs/one/pid"));
            let ended = std::process::Command::new("kill")
                .args(["-INT", "--", &format!("-{}", pid.trim())])
                .status();
            assert!(ended.unwrap().success());
            while second.engine.access(&job).is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(second.lines().contains("the application ended by itself"));
            second.engine.stop(&job).await.unwrap();
        })
        .await;
}

#[tokio::test]
async fn a_failed_start_says_why_and_leaves_nothing_running() {
    let fixture = Fixture::new(1);
    drop(fixture.host().unwrap());
    fixture.settings(|settings| {
        settings["environment"] = json!({
            "FAIL": "1",
            "COMPOSE_PROJECT_NAME": "{name}-own",
            "DESK_ADDRESS": "http://127.0.0.1:{port}",
        });
    });
    let host = fixture.host().unwrap();
    LocalSet::new()
        .run_until(async {
            for _ in 0..2 {
                let mut job = host.job("one");
                let failed = host.start(&mut job).await.unwrap_err().to_string();
                assert!(
                    failed.contains("\"make local\" ended with exit code 2"),
                    "{failed}"
                );
                assert_eq!(job.unit, None);
            }
        })
        .await;
    let output = read(&fixture.data.join("application-runs/one/output.log"));
    assert!(output.contains("The database image is missing"));
    let name = output.split("Starting as tenka-").nth(1).unwrap();
    let (owner, rest) = name.split_at(8);
    assert!(owner.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(rest.starts_with("-1-own\n"), "{rest}");
}

#[tokio::test]
async fn a_second_environment_needs_a_higher_limit() {
    let fixture = Fixture::new(1);
    let host = fixture.host().unwrap();
    assert_eq!(
        host.engine
            .maximum_instances(&host.problem.definition)
            .unwrap(),
        1
    );
    LocalSet::new()
        .run_until(async {
            let (mut one, mut two) = (host.job("one"), host.job("two"));
            host.start(&mut one).await.unwrap();
            let refused = host.start(&mut two).await.unwrap_err();
            assert_eq!(refused.host_error().unwrap().status, 409);
            assert!(refused.to_string().contains("at most 1 time(s) at once"));
            assert_eq!(two.unit, None);
            host.engine.stop(&one).await.unwrap();
        })
        .await;
}

#[test]
fn the_draft_stays_as_the_organizer_edited_it() {
    let fixture = Fixture::new(1);
    drop(fixture.host().unwrap());
    let metadata = fixture.draft().join("metadata.json");
    let mut edited: Value = serde_json::from_str(&read(&metadata)).unwrap();
    edited["name"] = "Find the address".into();
    fs::write(&metadata, edited.to_string()).unwrap();
    let checks = |checks: Value| fixture.settings(|settings| settings["checks"] = checks);

    checks(json!({ "answer": { "output": "desk-part-1.Address" } }));
    assert_eq!(fixture.host().unwrap().problem.name, "Find the address");
    for (wrong, reason) in [
        (json!({}), "missing: answer"),
        (
            json!({ "answer": { "output": "desk.Url" }, "extra": { "output": "desk.Url" } }),
            "not scored: extra",
        ),
        (
            json!({ "answer": { "output": "no stack" } }),
            "Stack.OutputKey",
        ),
        (
            json!({ "answer": { "command": [] } }),
            "must name a program",
        ),
        (
            json!({ "answer": { "text": "guess" } }),
            "a check needs either",
        ),
    ] {
        checks(wrong);
        let refused = fixture.host().err().unwrap().to_string();
        assert!(refused.contains(reason), "{refused}");
    }
}

#[tokio::test]
async fn an_answer_can_be_a_stack_output_and_lines_can_be_shared() {
    let fixture = Fixture::new(1);
    drop(fixture.host().unwrap());
    fixture.settings(|settings| {
        settings["checks"] = json!({ "answer": { "output": "desk-part-1.Address" } });
        settings["outputs"] = json!(["desk-part-1.Address"]);
        settings["ready"] = json!("sign in as");
        settings["share"] = json!([{ "label": "Portal", "line": "Portal: " }]);
    });
    let host = fixture.host().unwrap();
    LocalSet::new()
        .run_until(async {
            let mut job = host.job("one");
            host.start(&mut job).await.unwrap();
            let access = host.engine.access(&job).unwrap();
            // A line is shown without the colors that it has in a terminal.
            assert_eq!(
                access["Portal"],
                "Portal: https://portal.example.test/ (sign in as admin)"
            );
            assert_eq!(
                access["desk-part-1.Address"],
                "https://desk-part-1.example.test"
            );
            for (answer, correct) in [
                (" https://desk-part-1.example.test\n", true),
                ("https://desk-part-2.example.test", false),
            ] {
                let verdict = host.engine.verify(&job, answer, None).await.unwrap();
                assert_eq!(verdict.correct, correct);
            }
            host.engine.stop(&job).await.unwrap();
        })
        .await;
}
