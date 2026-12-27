//! Pages that a stack serves itself, which participants open through a gateway of the host.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use serde_json::Value;
use support::simulator::{PAGE, TOKEN, flag_of, page_target, play_url};
use support::{ENDPOINT, Entrant, Stage, refusal, run, snapshot};
use tenkacloud_cloud::stack_offer;
use tenkacloud_core::engine::{RuntimeEngine, SurfaceRequest};
use tenkacloud_core::error::Result;
use tenkacloud_https::message::Response;

const ID: &str = "sample-page";

fn asks(method: &'static str, path: &str) -> SurfaceRequest {
    SurfaceRequest {
        method,
        path: path.into(),
        query: None,
        content_type: None,
        body: Vec::new(),
    }
}

async fn problem(stage: &Stage, team: &Entrant) -> Result<Value> {
    Ok(stage.get(team, "/portal/me").await?["problems"][0].clone())
}

/// What a team asks of its page reaches that page alone, with nothing of the team's own identity.
#[test]
fn a_team_reaches_the_page_of_its_own_stack_and_nothing_else_of_the_simulator() {
    run(async {
        let stage = Stage::plain().await?;
        let (event, teams) = stage.play(&[ID], &["alpha", "beta"]).await?;
        let page = |method: &str| stage.simulator.made(&format!("{method} page"));
        for (index, team) in teams.iter().enumerate() {
            let job = stage.job(team, ID);
            assert!(stage.engine.requires_gateway(&job.definition)?);
            assert_eq!(
                stage.engine.surface(&job)?,
                format!("{ENDPOINT}/play/"),
                "only the origin and the path of the stage"
            );
            let policy = stage.engine.gateway_policy(&job)?.unwrap();
            assert!(policy.application_routes && policy.denied_paths.is_empty());
            let relay = stage.engine.surface_relay(&job)?.unwrap();
            let answer = relay.ask(asks("GET", "/play/")).await?;
            assert_eq!((answer.status, &*answer.body), (200, PAGE.as_bytes()));
            assert_eq!(answer.content_type, "text/html; charset=utf-8");
            // The installation's own bootstrap is the first stack.
            let made = page("GET").pop().unwrap();
            assert_eq!(made.field("target"), page_target(index + 1));
            let token = ("x-simulator-token".to_owned(), TOKEN.to_owned());
            assert_eq!(made.headers, std::slice::from_ref(&token));

            let posted = SurfaceRequest {
                query: Some("team=1".into()),
                content_type: Some("application/json".into()),
                body: br#"{"do":"start"}"#.to_vec(),
                ..asks("POST", "/play/")
            };
            let answer = relay.ask(posted).await?;
            assert_eq!(answer.content_type, "application/json; charset=utf-8");
            let received: Value = serde_json::from_slice(&answer.body)?;
            assert_eq!(received["received"], r#"{"do":"start"}"#);
            let made = page("POST").pop().unwrap();
            let target = format!("{}?team=1", page_target(index + 1));
            assert_eq!(made.field("target"), target);
            let kind = ("content-type".to_owned(), "application/json".to_owned());
            assert_eq!(made.headers, [token, kind]);

            stage.simulator.take();
            for other in ["/", "/play", "/play/other", "/_simulator/v1/capabilities"] {
                let refused = refusal(relay.ask(asks("GET", other)).await);
                assert_eq!(refused.0.0, 404, "{other}");
            }
            assert!(stage.simulator.take().is_empty());
        }
        // A relay that outlives its stack finds nothing any more.
        let job = stage.job(&teams[0], ID);
        let relay = stage.engine.surface_relay(&job)?.unwrap();
        stage.remove(&event).await?;
        assert_eq!(relay.ask(asks("GET", "/play/")).await?.status, 404);
        Ok(())
    });
}

#[test]
fn the_address_that_only_aws_answers_and_the_flag_stay_hidden() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &["alpha"]).await?;
        let job = stage.job(&teams[0], ID);
        let shown = problem(&stage, &teams[0]).await?;
        let outputs = shown["stackOutputs"].as_object().unwrap();
        let names: Vec<_> = outputs.keys().collect();
        assert_eq!(names, ["ParticipantViewerRoleArn"]);
        let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap())?;
        let flag = flag_of(unit["stackName"].as_str().unwrap());
        assert!(!shown.to_string().contains("amazonaws.com"));
        assert!(!shown.to_string().contains(&flag));
        // The host's own gateway takes the place of the output under the same name.
        let links = stage.engine.surfaces(&job)?.unwrap();
        assert_eq!(links, [("PageUrl".to_owned(), format!("{ENDPOINT}/play/"))]);
        let body = serde_json::json!({ "problemId": ID, "flag": flag });
        let scored = stage.post(&teams[0], "/portal/me/submit-flag", body);
        assert_eq!(scored.await?["kind"], "ok");
        Ok(())
    });
}

#[test]
fn an_environment_is_ready_only_once_its_page_answers() {
    run(async {
        let stage = Stage::plain().await?;
        stage.account().await?;
        let (event, _) = stage.create(&[ID], &["alpha"]).await?;
        stage.simulator.page_status.set(502);
        stage.deploy(&event).await?;
        let failed = stage.jobs(&event).remove(0);
        assert_eq!(failed.status.as_str(), "FAILED");
        let error = failed.error.unwrap();
        assert!(error.contains("its page answered HTTP 502"), "{error}");
        stage.simulator.page_status.set(200);
        stage.retry(&event).await?;
        assert_eq!(stage.job_states(&event), ["COMPLETE"]);
        assert_eq!(stage.simulator.made("DeleteStack").len(), 1);
        Ok(())
    });
}

#[test]
fn an_answer_that_is_no_page_is_an_error() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&[ID], &["alpha"]).await?;
        let relay = stage.engine.surface_relay(&stage.job(&teams[0], ID))?;
        let relay = relay.unwrap();
        let answers: [fn() -> Response; 2] = [
            || Response::new(302, "").header("location", "https://evil.example/"),
            || Response::new(200, vec![b' '; 2 * 1024 * 1024 + 1]),
        ];
        for answer in answers {
            stage.simulator.on(move |call| {
                let page = call.operation == "GET page";
                async move { page.then(|| Ok(answer())) }
            });
            assert!(relay.ask(asks("GET", "/play/")).await.is_err());
        }
        Ok(())
    });
}

#[test]
fn a_stack_without_a_page_needs_no_gateway() {
    run(async {
        let stage = Stage::plain().await?;
        let (_, teams) = stage.play(&["sample-parameter"], &["alpha"]).await?;
        let job = stage.job(&teams[0], "sample-parameter");
        assert!(!stage.engine.requires_gateway(&job.definition)?);
        assert_eq!(job.offset, 0);
        assert!(stage.engine.surfaces(&job)?.is_none());
        assert!(stage.engine.gateway_policy(&job)?.is_none());
        assert!(stage.engine.surface_relay(&job)?.is_none());
        assert_eq!(
            refusal(stage.engine.surface(&job)).0,
            (409, "console_unavailable".into())
        );
        Ok(())
    });
}

/// On AWS the address is public, so participants open it themselves.
#[test]
fn aws_itself_needs_no_relay() {
    run(async {
        let stage = Stage::amazon().await?;
        let (_, teams) = stage.play(&[ID], &["alpha"]).await?;
        let job = stage.job(&teams[0], ID);
        assert!(!stage.engine.requires_gateway(&job.definition)?);
        assert!(stage.engine.surface_relay(&job)?.is_none());
        let shown = problem(&stage, &teams[0]).await?;
        assert_eq!(shown["stackOutputs"]["PageUrl"], play_url(0));
        assert!(stage.simulator.made("GET page").is_empty());
        Ok(())
    });
}

/// Shared hosting has no gateway, so a page on a Simulator would be a dead link there.
#[test]
fn a_host_that_cannot_relay_pages_does_not_offer_the_problem() {
    run(async {
        let stage = Stage::plain().await?;
        let offered = |features: &_| -> Result<Vec<String>> {
            let problems = stack_offer(&[snapshot()], features)?.problems.into_iter();
            Ok(problems.map(|problem| problem.problem_id).collect())
        };
        let mut features = stage.hosting.features().clone();
        assert!(offered(&features)?.contains(&ID.to_owned()));
        features.pages = false;
        assert!(!offered(&features)?.contains(&ID.to_owned()));
        Ok(())
    });
}
