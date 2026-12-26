//! Prerequisites: what a locked problem still shows, and the bonus its gate pays exactly once.

mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::{Entrant, FakeEngine, Host, refusal, run};
use tenkacloud_core::error::Result;
use tenkacloud_core::store::HostStore;

const LOCKED: (u16, &str) = (409, "challenge_prerequisite_not_met");

fn gate() -> Value {
    json!({
        "gateProblemId": "first", "unlockTargetIds": ["second"],
        "defaultPolicy": "required", "completionBonus": 50,
    })
}

struct Match {
    f: Host,
    event: String,
    teams: Vec<Entrant>,
}

impl Match {
    async fn start() -> Result<Self> {
        let f = Host::start(FakeEngine::with(&["first", "second"])).await?;
        let (event, teams) = f.create(&["first", "second"], &["red", "blue"]).await?;
        f.deploy(&event).await?;
        f.start_event(&event).await?;
        Ok(Self { f, event, teams })
    }
    async fn enable(&self, enabled: bool) -> Result<Value> {
        let body = json!({ "key": "challengePrerequisiteGate", "enabled": enabled });
        Ok(self
            .f
            .admin("PUT", "/feature-flags", Some(body))
            .await?
            .body)
    }
    fn path(&self) -> String {
        format!("/events/{}/progression-gate", self.event)
    }
    async fn configure(&self, gate: Value) -> Result<Value> {
        Ok(self.f.admin("PUT", &self.path(), Some(gate)).await?.body)
    }
    async fn solve(&self, team: usize, problem: &str) -> Result<Value> {
        let body = json!({ "problemId": problem, "flag": "right" });
        let team = &self.teams[team];
        let answer = self
            .f
            .play(team, "POST", "/portal/me/submit-flag", Some(body));
        Ok(answer.await?.body)
    }
    async fn page(&self, team: usize) -> Result<Value> {
        let page = self.f.play(&self.teams[team], "GET", "/portal/me", None);
        Ok(page.await?.body)
    }
    fn score(&self, team: usize) -> Result<f64> {
        Ok(self.f.store.team(&self.teams[team].team_id)?.score.0)
    }
}

fn swapped() -> Value {
    let mut gate = gate();
    gate["gateProblemId"] = "second".into();
    gate["unlockTargetIds"] = json!(["first"]);
    gate
}

/// Another terminal's change, made while the engine was still at work.
fn meanwhile_locked(store: &Rc<HostStore>, event: &str) -> Box<dyn FnOnce()> {
    let (store, event) = (Rc::clone(store), event.to_owned());
    Box::new(move || {
        let mut event = store
            .event(&event)
            .unwrap_or_else(|error| panic!("{error}"));
        event.progression_gate = Some(swapped());
        store
            .put_event(&event)
            .unwrap_or_else(|error| panic!("{error}"));
    })
}

#[test]
fn a_locked_problem_opens_for_the_team_that_completed_its_gate_only() {
    run(async {
        let m = Match::start().await?;
        assert_eq!(
            refusal(m.configure(gate()).await.map(ok)).1,
            "feature_disabled"
        );
        assert_eq!(
            m.enable(true).await?,
            json!({ "flags": { "challengePrerequisiteGate": true } })
        );
        assert_eq!(m.configure(gate()).await?["progressionGate"], gate());

        let page = m.page(0).await?;
        assert_eq!(
            page["progression"],
            json!({
                "gateProblemId": "first", "gateCompleted": false, "policy": "required",
                "completionBonus": 50, "lockedProblemIds": ["second"],
            })
        );
        // The card stays, without anything that would help to solve it.
        let card = &page["problems"][1];
        assert_eq!(card["problemId"], "second");
        assert_eq!(card["instructions"], "");
        assert_eq!(card["stackOutputs"], json!({}));
        for (method, path, body) in [
            (
                "POST",
                "/portal/me/submit-flag",
                json!({ "problemId": "second", "flag": "x" }),
            ),
            (
                "POST",
                "/portal/me/problems/second/hints/one/reveal",
                json!({}),
            ),
        ] {
            let refused = refusal(m.f.play(&m.teams[0], method, path, Some(body)).await);
            assert_eq!((refused.0, &*refused.1), LOCKED, "{path}");
        }

        assert_eq!(m.solve(0, "first").await?["totalScore"], 150);
        assert_eq!(
            m.page(0).await?["progression"]["lockedProblemIds"],
            json!([])
        );
        assert_eq!(m.solve(0, "second").await?["totalScore"], 250);
        assert_eq!(m.page(1).await?["progression"]["gateCompleted"], false);
        assert_eq!(refusal(m.solve(1, "second").await.map(ok)).1, LOCKED.1);

        // Another configuration does not pay the same completion again.
        assert_eq!(
            m.f.admin("DELETE", &m.path(), None).await?.body,
            json!({ "removed": true })
        );
        let mut generous = gate();
        generous["completionBonus"] = 900.into();
        m.configure(generous).await?;
        assert_eq!(m.score(0)?, 250.0);
        assert_eq!(m.page(0).await?["progression"]["gateCompleted"], true);

        // Switched off, nothing is locked and nothing can be configured; the gate itself stays.
        m.enable(false).await?;
        assert!(m.page(1).await?.get("progression").is_none());
        assert_eq!(m.solve(1, "second").await?["correct"], true);
        assert_eq!(refusal(m.f.admin("DELETE", &m.path(), None).await).0, 409);
        let shown = m.f.admin("GET", &m.path(), None).await?.body;
        assert_eq!(shown["progressionGate"]["completionBonus"], 900);
        Ok(())
    });
}

fn ok(body: Value) -> tenkacloud_core::api::ApiResponse {
    tenkacloud_core::api::ApiResponse::ok(body)
}

#[test]
fn a_gate_completed_while_the_feature_was_off_pays_when_it_is_switched_on() {
    run(async {
        let m = Match::start().await?;
        m.enable(true).await?;
        m.configure(gate()).await?;
        m.enable(false).await?;
        assert_eq!(m.solve(0, "first").await?["totalScore"], 100);
        m.enable(true).await?;
        assert_eq!(m.score(0)?, 150.0);
        m.enable(true).await?;
        assert_eq!(m.score(0)?, 150.0);
        assert_eq!(m.score(1)?, 0.0);
        Ok(())
    });
}

#[test]
fn a_team_can_be_let_through_and_a_gate_can_pay_nothing() {
    run(async {
        let m = Match::start().await?;
        m.enable(true).await?;
        let mut config = gate();
        config["completionBonus"] = 0.into();
        config["teamOverrides"] =
            json!({ (m.teams[1].team_id.clone()): { "policy": "off", "completionBonus": 7 } });
        m.configure(config.clone()).await?;
        assert_eq!(m.solve(1, "second").await?["totalScore"], 100);
        assert_eq!(m.solve(1, "first").await?["totalScore"], 207);
        assert_eq!(refusal(m.solve(0, "second").await.map(ok)).1, LOCKED.1);
        assert_eq!(m.solve(0, "first").await?["totalScore"], 100);
        // Nothing was a bonus as well, so a later one does not follow.
        config["completionBonus"] = 50.into();
        m.configure(config).await?;
        assert_eq!(m.score(0)?, 100.0);
        Ok(())
    });
}

#[test]
fn only_a_gate_of_this_event_is_accepted() {
    run(async {
        let m = Match::start().await?;
        m.enable(true).await?;
        let stranger = m.f.create(&["first", "second"], &["green"]).await?.1;
        let changed = |key: &str, value: Value| {
            let mut gate = gate();
            gate[key] = value;
            gate
        };
        let foreign = json!({ (stranger[0].team_id.clone()): { "policy": "off" } });
        for (config, reason) in [
            (
                changed("gateProblemId", json!("other")),
                "gate_problem_not_in_event",
            ),
            (
                changed("unlockTargetIds", json!(["other"])),
                "unlock_target_not_in_event",
            ),
            (changed("teamOverrides", foreign), "unknown_override_team"),
            (changed("unlockTargetIds", json!(["first"])), ""),
            (changed("unlockTargetIds", json!([])), ""),
            (changed("defaultPolicy", json!("sometimes")), ""),
            (changed("completionBonus", json!(100_001)), ""),
            (changed("completionBonus", Value::Null), ""),
            (changed("note", json!("x")), ""),
        ] {
            let refused = refusal(m.configure(config.clone()).await.map(ok));
            assert_eq!(
                (refused.0, &*refused.1),
                (400, "invalid_progression_gate"),
                "{config}"
            );
            assert!(refused.2 == reason || reason.is_empty(), "{}", refused.2);
        }
        // What an earlier host stored wrongly closes the event for its teams, not for its
        // organizer.
        let mut event = m.f.store.event(&m.event)?;
        event.progression_gate = Some(changed("defaultPolicy", json!("sometimes")));
        m.f.store.put_event(&event)?;
        let refused = refusal(m.page(0).await.map(ok));
        assert_eq!((refused.0, &*refused.1), (503, "invalid_progression_gate"));
        assert_eq!(refusal(m.solve(0, "first").await.map(ok)).0, 503);
        let detail = format!("/events/{}", m.event);
        let detail = m.f.admin("GET", &detail, None).await?.body;
        assert_eq!(detail["progressionGateError"], "invalid_progression_gate");
        assert!(detail.get("progressionGate").is_none());
        m.enable(false).await?;
        m.page(0).await?;
        m.enable(true).await?;
        m.configure(gate()).await?;
        m.page(0).await?;
        Ok(())
    });
}

#[test]
fn a_problem_that_was_locked_during_a_check_awards_and_reveals_nothing() {
    run(async {
        let m = Match::start().await?;
        m.enable(true).await?;
        let hint = "/portal/me/problems/first/hints/one/reveal";
        for path in ["/portal/me/submit-flag", hint] {
            m.f.engine
                .meanwhile
                .replace(Some(meanwhile_locked(&m.f.store, &m.event)));
            let body = json!({ "problemId": "first", "flag": "right" });
            let refused = refusal(m.f.play(&m.teams[0], "POST", path, Some(body)).await);
            assert_eq!((refused.0, &*refused.1), LOCKED, "{path}");
            assert_eq!(m.score(0)?, 0.0);
            m.f.admin("DELETE", &m.path(), None).await?;
        }
        let revealed = m.f.play(&m.teams[0], "POST", hint, None).await?.body;
        assert_eq!(revealed["content"], "Look closer.");
        Ok(())
    });
}
