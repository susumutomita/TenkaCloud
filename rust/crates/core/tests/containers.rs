//! The container editor, and the Internet requests an organizer may approve.

mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::{Entrant, FakeEngine, Host, docker_problem, refusal, run};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Job, JobStatus, Problem};

const EDITOR: &str = "/portal/me/problems/alpha/workbench";

async fn begun(engine: Rc<FakeEngine>) -> Result<(Host, String, Vec<Entrant>)> {
    let f = Host::start(engine).await?;
    let (event, teams) = f.create(&["alpha"], &["red", "blue"]).await?;
    f.deploy(&event).await?;
    f.start_event(&event).await?;
    Ok((f, event, teams))
}

#[test]
fn an_editor_changes_only_the_running_container_of_its_own_team() {
    run(async {
        let (f, event, teams) = begun(FakeEngine::with(&["alpha"])).await?;
        let call = |method: &'static str, action: &str, body: Option<Value>| {
            let (f, team, path) = (&f, &teams[0], format!("{EDITOR}/{action}"));
            async move { f.play(team, method, &path, body).await }
        };
        let without = refusal(call("GET", "config", None).await);
        assert_eq!((without.0, &*without.1), (404, "workbench_not_supported"));
        f.engine.extras.set(true);

        assert_eq!(call("GET", "config", None).await?.body["action"], "config");
        let files = json!({ "files": { "app.py": "print(1)" } });
        let tested = call("POST", "test", Some(files.clone())).await?.body;
        assert_eq!(tested["body"], files);
        let both = json!({ "manual": { "step": "done" }, "files": {} });
        let prepared = call("POST", "prepare", Some(both.clone())).await?.body;
        assert_eq!(prepared["body"], both);

        let many: Value = (0..17)
            .map(|index| (index.to_string(), json!("")))
            .collect();
        for (method, action, body, status) in [
            ("POST", "config", None, 405),
            ("GET", "test", None, 405),
            ("GET", "config", Some(json!({ "x": 1 })), 400),
            ("GET", "config?file=a", None, 400),
            ("GET", "secrets", None, 404),
            ("GET", "config/more", None, 404),
            ("POST", "test", Some(json!({})), 400),
            (
                "POST",
                "test",
                Some(json!({ "files": {}, "team": "blue" })),
                400,
            ),
            ("POST", "test", Some(json!({ "files": many })), 400),
            ("POST", "test", Some(json!({ "files": { "a": 1 } })), 400),
            (
                "POST",
                "test",
                Some(json!({ "files": { "a": "x".repeat(65_537) } })),
                400,
            ),
            ("POST", "prepare", Some(files), 400),
        ] {
            let refused = refusal(call(method, action, body).await);
            assert_eq!(refused.0, status, "{method} {action}");
        }
        let other = f.play(
            &teams[0],
            "GET",
            "/portal/me/problems/beta/workbench/config",
            None,
        );
        assert_eq!(refusal(other.await).1, "unknown_problem");

        f.engine.failing.borrow_mut().insert("workbench".into());
        let broken = refusal(call("GET", "config", None).await);
        assert_eq!((broken.0, &*broken.1), (502, "workbench_unavailable"));
        f.engine.failing.borrow_mut().clear();

        // An environment that was replaced while its editor worked.
        let job = f.store.jobs_of(&event, &teams[0].team_id)?[0].clone();
        let (store, replaced) = (Rc::clone(&f.store), job.clone());
        f.engine.meanwhile.replace(Some(Box::new(move || {
            let job = Job {
                unit: Some("another".into()),
                ..replaced
            };
            store
                .put_job(&job)
                .unwrap_or_else(|error| panic!("{error}"));
        })));
        assert_eq!(refusal(call("GET", "config", None).await).1, "not_ready");
        f.store.put_job(&Job {
            status: JobStatus::Failed,
            ..job
        })?;
        assert_eq!(refusal(call("GET", "config", None).await).0, 409);
        Ok(())
    });
}

/// An exercise whose catalog asks for the Internet.
fn asking(digest: Option<&str>) -> Problem {
    let mut problem = docker_problem("alpha");
    let mut definition: Value = serde_json::from_str(&problem.definition).unwrap_or_default();
    definition["problem"]["internetAccess"] = json!([
        { "id": "time", "service": "app", "destination": "8.8.8.8", "port": 443, "purpose": "Time" },
        { "id": "feed", "service": "app", "destination": "9.9.9.9", "port": 443, "purpose": "Feed" },
    ]);
    if let Some(digest) = digest {
        definition["catalogSnapshot"] = json!({ "digest": digest });
    }
    problem.definition = definition.to_string().into();
    problem
}

#[test]
fn only_a_declared_request_of_the_pinned_problem_is_approved() {
    run(async {
        let engine = FakeEngine::default();
        engine
            .problems
            .replace(Rc::new(vec![asking(Some("d1")), docker_problem("beta")]));
        let f = Host::start(Rc::new(engine)).await?;
        let (event, _) = f.create(&["alpha", "beta"], &["red"]).await?;
        let base = format!("/events/{event}/internet-access");
        let path = format!("{base}/alpha");
        let approve = |ids: Value| {
            let body = json!({ "requestIds": ids });
            f.admin("PUT", &path, Some(body))
        };
        let shown = f.admin("GET", &base, None).await?.body;
        assert_eq!(shown["available"], false);
        assert_eq!(shown["problems"].as_array().map(Vec::len), Some(1));
        assert_eq!(shown["problems"][0]["requests"][0]["address"], "8.8.8.8");
        assert_eq!(shown["problems"][0]["grant"], Value::Null);
        // Without the isolated network an approval would be a promise nobody keeps.
        assert_eq!(refusal(approve(json!(["time"])).await).0, 409);
        f.engine.extras.set(true);

        for ids in [
            json!([]),
            json!(["time", "time"]),
            json!(["other"]),
            json!([1]),
        ] {
            assert_eq!(refusal(approve(ids).await).0, 400);
        }
        let more = json!({ "requestIds": ["time"], "address": "1.1.1.1" });
        assert_eq!(refusal(f.admin("PUT", &path, Some(more)).await).0, 400);
        f.engine.failing.borrow_mut().insert("internet".into());
        let protected = refusal(approve(json!(["time"])).await);
        assert_eq!((protected.0, &*protected.2), (409, "8.8.8.8 is protected."));
        f.engine.failing.borrow_mut().clear();
        assert!(f.calls().is_empty());

        let granted = approve(json!(["time", "feed"])).await?.body;
        assert_eq!(granted["requestIds"], json!(["feed", "time"]));
        let shown = f.admin("GET", &base, None).await?.body;
        assert_eq!(shown["problems"][0]["grant"], granted);
        for (method, path) in [
            ("PUT", format!("{base}/beta")),
            ("GET", path.clone()),
            ("DELETE", base.clone()),
        ] {
            assert_eq!(
                refusal(f.admin(method, &path, None).await).0,
                404,
                "{method}"
            );
        }
        f.admin("DELETE", &path, None).await?;
        let shown = f.admin("GET", &base, None).await?.body;
        assert_eq!(shown["problems"][0]["grant"], Value::Null);
        assert_eq!(f.calls(), ["grant alpha", "revoke alpha"]);
        Ok(())
    });
}

#[test]
fn a_problem_without_a_pinned_catalog_gets_no_internet() {
    run(async {
        let engine = FakeEngine::default();
        engine.extras.set(true);
        engine.problems.replace(Rc::new(vec![asking(None)]));
        let f = Host::start(Rc::new(engine)).await?;
        let (event, _) = f.create(&["alpha"], &["red"]).await?;
        let path = format!("/events/{event}/internet-access/alpha");
        let approve = f.admin("PUT", &path, Some(json!({ "requestIds": ["time"] })));
        let refused = refusal(approve.await);
        assert_eq!(
            refused.2,
            "Internet approval requires a pinned catalog snapshot."
        );
        Ok(())
    });
}
