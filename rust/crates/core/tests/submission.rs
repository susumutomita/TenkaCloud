//! Problems without an environment: a fixed answer, or a report the team vouches for itself.

mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::{Entrant, FakeEngine, Host, TestPlatform, refusal, run};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::submission::submission_catalog;
use tenkacloud_sqlite::LocalDatabase;

struct NoPlugins;

impl PluginLoader for NoPlugins {
    fn load(&self, _definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        Err(Fault::internal("There is no Battle here."))
    }
}

fn rows() -> Value {
    json!([
        {
            "problemId": "study-answer", "version": "v1", "name": "Fixed answer",
            "instructions": "Solve it on paper.", "artifact": "{\"question\":\"6 * 7\"}",
            "points": 100, "judge": { "kind": "answer", "answer": "42" },
        },
        {
            "problemId": "study-repair", "version": "v1", "name": "Repair",
            "instructions": "Report honestly.", "artifact": "{\"source\":\"\"}", "points": 60,
            "judge": { "kind": "self-report", "checks": ["normal-functionality", "security"] },
        },
    ])
}

async fn begun() -> Result<(Host, String, Vec<Entrant>)> {
    let docker = FakeEngine::with(&[]);
    let engine = CompetitionEngine::new(CompetitionParts {
        docker: Rc::clone(&docker) as _,
        offers_docker: true,
        cloud: None,
        clouds: None,
        applications: None,
        battles: Vec::new(),
        plugins: Rc::new(NoPlugins),
        submissions: submission_catalog(&rows().to_string())?,
        warnings: Vec::new(),
        left_out: Vec::new(),
    })?;
    let database = Rc::new(LocalDatabase::memory()?);
    let f = Host::serve(Rc::new(engine), docker, database, TestPlatform::start()).await?;
    let (event, teams) = f
        .create(&["study-answer", "study-repair"], &["red", "blue"])
        .await?;
    f.deploy(&event).await?;
    f.start_event(&event).await?;
    Ok((f, event, teams))
}

async fn send(f: &Host, team: &Entrant, problem: &str, envelope: Value) -> Result<Value> {
    let flag = envelope.to_string();
    let body = json!({ "problemId": problem, "flag": flag });
    let answer = f.play(team, "POST", "/portal/me/submit-flag", Some(body));
    Ok(answer.await?.body)
}

fn refused(answer: Result<Value>) -> (u16, String) {
    let (status, kind, _) = refusal(answer.map(tenkacloud_core::api::ApiResponse::ok));
    (status, kind)
}

#[test]
fn a_catalog_keeps_no_answer_and_accepts_only_fixed_judgements() {
    let read = |value: &Value| submission_catalog(&value.to_string());
    let first = read(&rows()).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|each| !each.definition.contains("\"42\"")));
    assert_eq!(read(&rows()).ok().map(|again| again == first), Some(true));

    let changed = |index: usize, key: &str, value: Value| {
        let mut rows = rows();
        rows[index][key] = value;
        rows
    };
    let report = |checks: Value| json!({ "kind": "self-report", "checks": checks });
    for invalid in [
        json!({}),
        json!([5]),
        changed(0, "points", json!(-100)),
        changed(0, "points", json!(1.5)),
        changed(0, "problemId", json!("../escape")),
        changed(0, "problemId", json!("study-repair")),
        changed(0, "name", json!(" ")),
        changed(0, "artifact", json!("[]")),
        changed(0, "instructions", json!("x".repeat(16_385))),
        changed(0, "judge", json!({ "kind": "guess" })),
        changed(0, "judge", json!({ "kind": "answer", "answer": "" })),
        changed(1, "judge", report(json!(["security"]))),
        changed(1, "judge", report(json!(["security", "other"]))),
        changed(
            1,
            "judge",
            report(json!(["security", "normal-functionality", "security"])),
        ),
        (0..41).map(|_| rows()[0].clone()).collect(),
    ] {
        assert!(read(&invalid).is_err(), "{invalid}");
    }
    assert!(submission_catalog(&" ".repeat(1024 * 1024 + 1)).is_err());
}

#[test]
fn an_answer_counts_once_and_a_report_is_marked_as_the_teams_own() {
    run(async {
        let (f, event, teams) = begun().await?;
        // Nothing runs for them.
        assert!(f.calls().is_empty());
        let page = f.play(&teams[0], "GET", "/portal/me", None).await?.body;
        assert!(!page.to_string().contains("digest"));
        let answer = page["problems"][0]["submission"].clone();
        assert_eq!(answer["kind"], "answer");
        assert_eq!(answer["assurance"], "server-checked-answer");
        assert!(answer.get("checks").is_none());
        let report = page["problems"][1]["submission"].clone();
        assert_eq!(report["assurance"], "self-reported");
        assert_eq!(
            report["checks"],
            json!(["normal-functionality", "security"])
        );

        let solve = |text: &str| json!({ "edition": answer["edition"], "answer": text });
        let red = &teams[0];
        let stale = json!({ "edition": "old", "answer": "42" });
        let stale = refused(send(&f, red, "study-answer", stale).await);
        assert_eq!(stale, (409, "edition_mismatch".into()));
        for wrong in [
            json!("42"),
            json!({ "edition": answer["edition"], "answer": 42 }),
        ] {
            assert_eq!(refused(send(&f, red, "study-answer", wrong).await).0, 400);
        }
        let wrong = send(&f, red, "study-answer", solve("41")).await?;
        assert_eq!(
            (&wrong["kind"], &wrong["wrongCount"]),
            (&json!("wrong"), &json!(1))
        );
        assert_eq!(wrong["totalScore"], 0);
        let right = send(&f, red, "study-answer", solve("42")).await?;
        assert_eq!(
            (&right["kind"], &right["scoreDelta"]),
            (&json!("ok"), &json!(100))
        );
        let again = send(&f, red, "study-answer", solve("42")).await?;
        assert_eq!(
            (&again["kind"], &again["scoreDelta"]),
            (&json!("already_scored"), &json!(0))
        );

        let vouch = |normal: Value, security: Value| {
            let checks = json!({ "normal-functionality": normal, "security": security });
            json!({ "edition": report["edition"], "checks": checks })
        };
        for body in [
            vouch(json!("yes"), json!(true)),
            json!({ "edition": report["edition"], "checks": { "security": true } }),
            json!({ "edition": report["edition"] }),
        ] {
            assert_eq!(refused(send(&f, red, "study-repair", body).await).0, 400);
        }
        let half = send(&f, red, "study-repair", vouch(json!(false), json!(true))).await?;
        assert_eq!(half["kind"], "wrong");
        let whole = send(&f, red, "study-repair", vouch(json!(true), json!(true))).await?;
        assert_eq!(whole["totalScore"], 160);
        let entry = f.store.team(&red.team_id)?.score_events[0].clone();
        assert_eq!(entry.source, "self-report");
        assert_eq!(entry.assurance.as_deref(), Some("self-reported"));
        assert_eq!(f.store.team(&teams[1].team_id)?.score.0, 0.0);

        // Such a competition has no prerequisites.
        let flag = json!({ "key": "challengePrerequisiteGate", "enabled": true });
        f.admin("PUT", "/feature-flags", Some(flag)).await?;
        let gate = json!({
            "gateProblemId": "study-answer", "unlockTargetIds": ["study-repair"],
            "defaultPolicy": "required",
        });
        let path = format!("/events/{event}/progression-gate");
        assert_eq!(refusal(f.admin("PUT", &path, Some(gate)).await).0, 400);
        Ok(())
    });
}

#[test]
fn archived_submission_history_is_not_an_environment() {
    run(async {
        let (host, event, _) = begun().await?;
        let path = format!("/events/{event}");
        host.admin("POST", &format!("{path}/end"), None).await?;
        host.admin("POST", &format!("{path}/archive"), None).await?;
        let detail = host.admin("GET", &path, None).await?.body;
        assert_eq!(detail["teardownStatus"], "complete");
        assert_eq!(detail["cloudChargesPossible"], false);
        assert_eq!(
            detail["deploymentsByProblem"]["study-answer"][0]["retainedEnvironment"],
            false
        );
        Ok(())
    });
}
