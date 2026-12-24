//! The container's own verdict on a submission. The platform holds no answer and compares
//! nothing: it forwards the submission and validates only the shape of what comes back.

use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::{fail, js, object};
use tenkacloud_https::http::within;
use tenkacloud_https::message::Request;

use crate::loopback::{loopback_url, origin, send};

const TIMEOUT_MS: u64 = 5_000;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Verdict {
    pub correct: bool,
    /// Overrides the declared points of a single-answer problem.
    pub points: Option<f64>,
    /// What the container chose to tell the player.
    pub message: Option<String>,
}

pub(crate) struct Submission<'a> {
    pub text: &'a str,
    pub team_id: &'a str,
    pub problem_id: &'a str,
    /// The checkpoint to judge, which the container must name in its verdict.
    pub checkpoint: Option<&'a str>,
}

pub(crate) async fn verify(verify_url: &str, submission: &Submission<'_>) -> Result<Verdict> {
    let url = loopback_url(verify_url, "verifyUrl")?;
    let mut body = object!({});
    js::insert_some(&mut body, "checkpointId", submission.checkpoint);
    body.insert("submission".into(), submission.text.into());
    body.insert(
        "context".into(),
        json!({ "teamId": submission.team_id, "problemId": submission.problem_id }),
    );
    let origin = origin(&url);
    let request = Request::post(url, Value::Object(body).to_string())
        .header("content-type", "application/json")
        .header("accept", "application/json");
    let unreachable = |_| {
        Fault::internal(format!(
            "problem container /verify is unreachable at {origin}"
        ))
    };
    let exchange = async {
        let response = send(request).await.map_err(unreachable)?;
        if !response.ok() {
            fail!(
                "problem container /verify returned HTTP {}",
                response.status
            );
        }
        let body = response.read_within(MAX_RESPONSE_BYTES).await;
        match body.map_err(unreachable)? {
            Some(body) => Ok(body),
            None => fail!("problem container /verify response exceeds {MAX_RESPONSE_BYTES} bytes"),
        }
    };
    // Distinguish the deadline, which carries no better reason, from what the exchange reported.
    let body = within(TIMEOUT_MS, async { Ok(exchange.await) })
        .await
        .map_err(unreachable)??;
    let Ok(answer) = serde_json::from_slice::<Value>(&body) else {
        fail!("problem container /verify returned a non-JSON body")
    };
    let (verdict, echoed) = verdict(&answer).map_err(|field| {
        Fault::internal(format!(
            "problem container /verify returned an invalid verdict: {field}"
        ))
    })?;
    if let Some(checkpoint) = submission.checkpoint
        && echoed != Some(checkpoint)
    {
        let echoed = echoed.map_or("undefined".into(), |echoed| json!(echoed).to_string());
        fail!(
            "problem container /verify did not echo checkpointId \"{checkpoint}\" (got {echoed})"
        );
    }
    Ok(verdict)
}

/// The verdict and the checkpoint it names, or what is wrong with it.
fn verdict(answer: &Value) -> Result<(Verdict, Option<&str>), &'static str> {
    let answer = answer.as_object().ok_or("it is not an object")?;
    let text = |name: &str, max: usize| match answer.get(name) {
        None => Ok(None),
        Some(Value::String(text)) if js::length(text) <= max => Ok(Some(text.as_str())),
        Some(_) => Err(()),
    };
    let points = match answer.get("points") {
        None => None,
        Some(points) => {
            let points = points.as_f64().filter(|points| *points >= 0.0);
            Some(points.ok_or("points must be a non-negative number")?)
        }
    };
    let correct = answer.get("correct").and_then(Value::as_bool);
    let message = text("message", 2_000);
    let verdict = Verdict {
        correct: correct.ok_or("correct must be a boolean")?,
        points,
        message: message
            .map_err(|()| "message must be a string of at most 2000 characters")?
            .map(str::to_owned),
    };
    let checkpoint = text("checkpointId", 200);
    let checkpoint = checkpoint.map_err(|()| "checkpointId must be a string")?;
    Ok((verdict, checkpoint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::serve;

    async fn judge(
        status: &str,
        body: &str,
        checkpoint: Option<&str>,
    ) -> Result<(Verdict, String)> {
        let server = serve(status, body).await;
        let submission = Submission {
            text: "guess",
            team_id: "local",
            problem_id: "sample",
            checkpoint,
        };
        let verdict = verify(&format!("{}/verify", server.origin), &submission).await?;
        Ok((verdict, server.request()))
    }

    #[tokio::test]
    async fn the_submission_and_its_checkpoint_reach_the_container() {
        let body = r#"{"correct":true,"points":7.5,"checkpointId":"b","extra":1}"#;
        let (verdict, request) = judge("200 OK", body, Some("b")).await.unwrap();
        assert_eq!((verdict.correct, verdict.points), (true, Some(7.5)));
        assert!(request.starts_with("POST /verify HTTP/1.1\r\n"));
        assert!(request.ends_with(
            r#"{"checkpointId":"b","submission":"guess","context":{"teamId":"local","problemId":"sample"}}"#
        ));
    }

    #[tokio::test]
    async fn a_verdict_that_cannot_be_trusted_is_an_error_not_a_wrong_answer() {
        let long = format!(r#"{{"correct":false,"message":"{}"}}"#, "x".repeat(2001));
        let huge = format!(r#"{{"correct":true,"x":"{}"}}"#, "x".repeat(70_000));
        for (status, body, checkpoint, message) in [
            ("500 Oops", "{}", None, "returned HTTP 500"),
            (
                "302 Found",
                "{}",
                None,
                "is unreachable at http://127.0.0.1:",
            ),
            ("200 OK", "<html>", None, "non-JSON body"),
            ("200 OK", "[]", None, "not an object"),
            (
                "200 OK",
                r#"{"correct":"yes"}"#,
                None,
                "correct must be a boolean",
            ),
            (
                "200 OK",
                r#"{"correct":true,"points":-1}"#,
                None,
                "points must be",
            ),
            (
                "200 OK",
                r#"{"correct":true,"points":null}"#,
                None,
                "points must be",
            ),
            ("200 OK", &long, None, "message must be"),
            ("200 OK", &huge, None, "exceeds 65536 bytes"),
            (
                "200 OK",
                r#"{"correct":true}"#,
                Some("b"),
                "did not echo checkpointId \"b\" (got undefined)",
            ),
            (
                "200 OK",
                r#"{"correct":true,"checkpointId":"a"}"#,
                Some("b"),
                "(got \"a\")",
            ),
        ] {
            let refused = judge(status, body, checkpoint)
                .await
                .unwrap_err()
                .to_string();
            assert!(refused.contains(message), "{refused}");
        }
        let submission = Submission {
            text: "",
            team_id: "",
            problem_id: "",
            checkpoint: None,
        };
        let refused = verify("http://192.0.2.1/verify", &submission).await;
        assert!(refused.unwrap_err().to_string().starts_with("Refusing"));
    }
}
