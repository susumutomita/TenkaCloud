//! What went wrong, in words that help whoever reads them.

use serde_json::Value;
use tenkacloud_ui::http::Failure;
use tenkacloud_ui::i18n::T;

/// Why an answer, a hint or an address was not taken.
pub fn explain(t: T, failure: &Failure) -> String {
    let reason = failure.reason();
    match (failure.status(), reason) {
        (0, _) => t.text("friendly_error.network"),
        (401, _) => t.text("friendly_error.auth_expired"),
        (_, Some("invalid_url")) => t.text("friendly_error.invalid_url"),
        (_, Some("challenge_prerequisite_not_met")) => t.text("friendly_error.prerequisite_locked"),
        (_, Some("scoring_not_started")) => t.text("problem_panel.scoring_gate_not_started_no_eta"),
        (_, Some("scoring_ended")) => t.text("problem_panel.scoring_gate_ended_no_eta"),
        (_, Some("scoring_locked" | "scoring_not_active")) => {
            t.text("problem_panel.scoring_gate_paused")
        }
        (400 | 409, _) => {
            let message = failure.detail("message").and_then(Value::as_str);
            let why = message.or(reason).map_or(failure.to_string(), Into::into);
            t.fill("friendly_error.validation_generic", [("code", why)])
        }
        _ => failure.to_string(),
    }
}

#[cfg(test)]
pub fn refused(status: u16, body: Value) -> Failure {
    let text = body.to_string();
    Failure::Refused { status, body, text }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn says_what_helps() {
        screen(json!({}), |shown| {
            let t = shown.t;
            let say = |status, body| explain(t, &refused(status, body));
            let expired = say(401, json!({}));
            assert_eq!(expired, t.text("friendly_error.auth_expired"));
            let locked = say(409, json!({ "error": "scoring_locked" }));
            assert_eq!(locked, t.text("problem_panel.scoring_gate_paused"));
            let known = json!({ "error": "conflict", "message": "Too late." });
            assert!(say(409, known).contains("Too late."));
            assert!(say(400, json!({ "error": "too_long" })).contains("too_long"));
            assert_eq!(say(502, json!({ "error": "x" })), "API 502: x");
        });
    }
}
