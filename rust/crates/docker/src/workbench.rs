//! The editor contract of a running container. A participant never talks to these ports: the
//! authenticated host calls them and passes on only validated JSON.

use serde_json::{Map, Value, json};
use tenkacloud_catalog::parse_json;
use tenkacloud_core::engine::WorkbenchAction;
use tenkacloud_core::error::{Fault, Result, WorkbenchFailure};
use tenkacloud_core::{js, object};
use tenkacloud_https::http::within;
use tenkacloud_https::message::Request;

use crate::loopback::{loopback_url, send};

const TIMEOUT_MS: u64 = 30_000;
const MAX_RESPONSE_BYTES: usize = 1_000_000;

pub(crate) async fn request(
    verify_url: &str,
    action: WorkbenchAction,
    body: Option<&Value>,
) -> Result<Value> {
    const UNAVAILABLE: Fault = Fault::Workbench(WorkbenchFailure::Unavailable);
    let mut url = loopback_url(verify_url, "verifyUrl")?;
    url.set_path(&format!("/api/{}", action.as_str()));
    url.set_query(None);
    url.set_fragment(None);
    let reads = matches!(
        action,
        WorkbenchAction::Config | WorkbenchAction::Starter | WorkbenchAction::Inspect
    );
    let mut request = if reads {
        Request::get(url)
    } else {
        Request::post(url, body.map(Value::to_string).unwrap_or_default())
    };
    request = request.header("accept", "application/json");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let exchange = async {
        let response = send(request).await?;
        if response.status == 404 {
            return Err(Fault::Workbench(WorkbenchFailure::NotSupported));
        }
        if !response.ok() {
            return Err(UNAVAILABLE);
        }
        response.read_within(MAX_RESPONSE_BYTES).await
    };
    let answer = within(TIMEOUT_MS, exchange)
        .await
        .map_err(|fault| match fault {
            Fault::Workbench(_) => fault,
            _ => UNAVAILABLE,
        })?;
    answer
        .and_then(|answer| String::from_utf8(answer).ok())
        .and_then(|answer| parse_json(&answer).ok())
        .and_then(|answer| project(action, &answer))
        .ok_or(UNAVAILABLE)
}

/// Only the fields of the contract; `None` when the answer does not follow it.
fn project(action: WorkbenchAction, answer: &Value) -> Option<Value> {
    let answer = answer.as_object()?;
    match action {
        WorkbenchAction::Config => config(answer),
        WorkbenchAction::Starter => texts(Some(answer)),
        WorkbenchAction::Inspect => inspection(answer),
        WorkbenchAction::Test => Some(json!({
            "passed": answer.get("passed")?.as_bool()?,
            "output": text(answer.get("output"), 0, 1_000_000)?,
        })),
        WorkbenchAction::Prepare => preparation(answer),
    }
}

fn text(value: Option<&Value>, min: usize, max: usize) -> Option<&str> {
    let text = value?.as_str()?;
    (min..=max).contains(&js::length(text)).then_some(text)
}

fn texts(fields: Option<&Map<String, Value>>) -> Option<Value> {
    let fields = fields?;
    fields
        .values()
        .all(Value::is_string)
        .then(|| Value::Object(fields.clone()))
}

/// Between `min` and `max` items, each accepted by `item`.
fn list(
    value: Option<&Value>,
    (min, max): (usize, usize),
    item: impl Fn(&Value) -> Option<Value>,
) -> Option<Value> {
    let items = value?.as_array()?;
    if !(min..=max).contains(&items.len()) {
        return None;
    }
    items
        .iter()
        .map(item)
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

fn config(answer: &Map<String, Value>) -> Option<Value> {
    let file = |file: &Value| text(Some(file), 1, 240).map(Value::from);
    let checkpoint = |checkpoint: &Value| {
        let kind = checkpoint.get("kind")?.as_str()?;
        matches!(kind, "code" | "answer").then_some(())?;
        Some(json!({
            "id": text(checkpoint.get("id"), 1, 200)?,
            "label": text(checkpoint.get("label"), 1, 500)?,
            "kind": kind,
        }))
    };
    Some(json!({
        "id": text(answer.get("id"), 1, 200)?,
        "name": text(answer.get("name"), 1, 500)?,
        "description": text(answer.get("description"), 0, 5_000)?,
        "submittedFiles": list(answer.get("submittedFiles"), (1, 16), file)?,
        "checkpoints": list(answer.get("checkpoints"), (1, 32), checkpoint)?,
    }))
}

/// A container may report free-form state instead of prepared text.
fn inspection(answer: &Map<String, Value>) -> Option<Value> {
    let output = match text(answer.get("output"), 0, 1_000_000) {
        Some(output) => output.to_owned(),
        None => serde_json::to_string_pretty(answer).ok()?,
    };
    Some(json!({ "output": output }))
}

fn preparation(answer: &Map<String, Value>) -> Option<Value> {
    if answer.get("ok")?.as_bool()? {
        let submissions = answer.get("submissions").and_then(Value::as_object);
        return Some(json!({ "ok": true, "submissions": texts(submissions)? }));
    }
    let mut result = object!({ "ok": false, "output": text(answer.get("output"), 0, 20_000)? });
    if let missing @ Some(_) = answer.get("missingManual") {
        let name = |name: &Value| text(Some(name), 0, 200).map(Value::from);
        result.insert("missingManual".into(), list(missing, (0, 32), name)?);
    }
    Some(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::serve;

    async fn ask(action: WorkbenchAction, status: &str, answer: &str) -> (Result<Value>, String) {
        let server = serve(status, answer).await;
        let url = format!("{}/verify?x=1", server.origin);
        let body = json!({ "files": {} });
        let body =
            matches!(action, WorkbenchAction::Test | WorkbenchAction::Prepare).then_some(&body);
        (request(&url, action, body).await, server.request())
    }

    #[tokio::test]
    async fn only_contract_fields_are_passed_on() {
        use WorkbenchAction::{Config, Inspect, Prepare, Starter, Test};
        let config = r#"{"checkpoints":[{"id":"a","label":"A","kind":"code","x":1}],"id":"p","name":"P","description":"","submittedFiles":["main.py"],"secret":"x"}"#;
        for (action, answer, expected) in [
            (
                Config,
                config,
                r#"{"id":"p","name":"P","description":"","submittedFiles":["main.py"],"checkpoints":[{"id":"a","label":"A","kind":"code"}]}"#,
            ),
            (Starter, r#"{"main.py":"x"}"#, r#"{"main.py":"x"}"#),
            (Inspect, r#"{"output":"o","x":1}"#, r#"{"output":"o"}"#),
            (
                Inspect,
                r#"{"n":1.0,"empty":{}}"#,
                r#"{"output":"{\n  \"n\": 1,\n  \"empty\": {}\n}"}"#,
            ),
            (
                Test,
                r#"{"output":"","passed":false}"#,
                r#"{"passed":false,"output":""}"#,
            ),
            (
                Prepare,
                r#"{"ok":true,"submissions":{"a":"1"},"output":"x"}"#,
                r#"{"ok":true,"submissions":{"a":"1"}}"#,
            ),
            (
                Prepare,
                r#"{"ok":false,"output":"no","missingManual":["b"]}"#,
                r#"{"ok":false,"output":"no","missingManual":["b"]}"#,
            ),
        ] {
            let (result, request) = ask(action, "200 OK", answer).await;
            assert_eq!(result.unwrap().to_string(), expected);
            let method = if matches!(action, Test | Prepare) {
                "POST"
            } else {
                "GET"
            };
            let line = format!("{method} /api/{} HTTP/1.1\r\n", action.as_str());
            assert!(request.starts_with(&line), "{request}");
        }
    }

    #[tokio::test]
    async fn an_answer_outside_the_contract_is_unavailable() {
        use WorkbenchAction::{Config, Prepare, Starter, Test};
        for (action, status, answer) in [
            (Config, "200 OK", r#"{"id":"p"}"#),
            (Starter, "200 OK", r#"{"main.py":1}"#),
            (Starter, "200 OK", "[]"),
            (Test, "200 OK", r#"{"passed":"true","output":""}"#),
            (
                Prepare,
                "200 OK",
                r#"{"ok":false,"output":"","missingManual":null}"#,
            ),
            (Prepare, "503 Busy", "{}"),
            (Prepare, "307 Moved", "{}"),
            (Prepare, "200 OK", "text"),
        ] {
            let (result, _) = ask(action, status, answer).await;
            let expected = Fault::Workbench(WorkbenchFailure::Unavailable);
            assert_eq!(result.unwrap_err(), expected, "{answer}");
        }
        let (result, _) = ask(Config, "404 Not Found", "").await;
        let expected = Fault::Workbench(WorkbenchFailure::NotSupported);
        assert_eq!(result.unwrap_err(), expected);
    }
}
