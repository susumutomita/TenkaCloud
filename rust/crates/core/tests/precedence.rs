//! The first public refusal wins even when a later condition is also invalid.
mod support;
use serde_json::json;
use support::{FakeEngine, Host, refusal, run};

#[test]
fn gate_checks_shape_then_problem_then_targets_then_team_overrides() {
    run(async {
        let f = Host::start(FakeEngine::with(&["first", "second"])).await?;
        let (id, _) = f.create(&["first", "second"], &["red"]).await?;
        f.admin(
            "PUT",
            "/feature-flags",
            Some(json!({"key":"challengePrerequisiteGate","enabled":true})),
        )
        .await?;
        let path = format!("/events/{id}/progression-gate");
        for (problem, target, message) in [
            ("missing", "missing", "Invalid progression gate."),
            ("missing", "other", "gate_problem_not_in_event"),
            ("first", "other", "unlock_target_not_in_event"),
            ("first", "second", "unknown_override_team"),
        ] {
            let config = json!({
            "gateProblemId":problem,"unlockTargetIds":[target],"defaultPolicy":"required",
            "teamOverrides":{"unknown":{"policy":"off"}}
            });
            assert_eq!(
                refusal(f.admin("PUT", &path, Some(config)).await),
                (400, "invalid_progression_gate".into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn organizer_inputs_precede_registration_and_clock_checks() {
    run(async {
        let f = Host::start(FakeEngine::with(&["alpha"])).await?;
        let valid = json!({"name":"Cup","teams":[{"internalSlug":"red"}],"problems":[{"problemId":"alpha"}]});
        for (field, input, status, message) in [
            (
                "name",
                json!(""),
                400,
                "name must be a nonempty string of at most 120 characters.",
            ),
            (
                "problems",
                json!([]),
                400,
                "Choose at least one supported problem.",
            ),
            (
                "problems",
                json!([{"problemId":"unknown"}]),
                422,
                "Problem is not supported by local hosting: unknown",
            ),
            (
                "teams",
                json!([{"internalSlug":"X"}]),
                400,
                "Use lowercase letters, digits and hyphens for team slugs.",
            ),
            (
                "teams",
                json!([{"internalSlug":"red"},{"internalSlug":"red"}]),
                400,
                "Duplicate team slug.",
            ),
            (
                "scoringAuthority",
                json!("invalid"),
                400,
                "Invalid scoring authority.",
            ),
            (
                "scoringAuthority",
                json!("ctfd"),
                422,
                "CTFd scoring requires single-verdict Docker exercises.",
            ),
        ] {
            let mut body = valid.clone();
            body[field] = input;
            if field != "teams" {
                body["teams"] = json!([{"internalSlug":"X"}]);
            }
            assert_eq!(
                refusal(f.admin("POST", "/events", Some(body)).await),
                (status, "request_failed".into(), message.into())
            );
        }
        let (id, _) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        for (input, message) in [
            (
                json!(null),
                "timestamp must be a nonempty string of at most 40 characters.",
            ),
            (
                json!("2026-01-01"),
                "An ISO timestamp with a timezone is required.",
            ),
        ] {
            let body = json!({"startsAt":input,"endsAt":"invalid","scoreboardFreezeMinutes":200});
            assert_eq!(
                refusal(
                    f.admin("PATCH", &format!("/events/{id}/schedule"), Some(body))
                        .await
                ),
                (400, "request_failed".into(), message.into())
            );
        }
        Ok(())
    });
}
