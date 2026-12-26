//! The participant MCP server against a real host and against misbehaving servers.

mod support;

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use support::{Event, Fixture, PROBLEM, flag, run};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_host::mcp::ParticipantMcp;

type Audit = Arc<Mutex<Vec<Value>>>;

fn connect(base: &str, key: &str) -> Result<(Arc<ParticipantMcp>, Audit)> {
    let audit = Audit::default();
    let log = Arc::clone(&audit);
    let server = ParticipantMcp::new(base, key, move |entry| {
        if let Ok(mut log) = log.lock() {
            log.push(entry);
        }
    })?;
    Ok((Arc::new(server), audit))
}

fn tool(server: &ParticipantMcp, name: &str, arguments: &Value) -> (Value, bool) {
    let parameters = json!({ "name": name, "arguments": arguments });
    let message =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": parameters });
    let result = server.answer(&message).unwrap_or_default()["result"].take();
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    (
        serde_json::from_str(text).unwrap_or_default(),
        result["isError"] == true,
    )
}

/// The client blocks, so it must not share the host's thread.
async fn call(server: &Arc<ParticipantMcp>, name: &'static str, arguments: Value) -> Result<Value> {
    let server = Arc::clone(server);
    let called = tokio::task::spawn_blocking(move || tool(&server, name, &arguments).0).await;
    called.map_err(|error| Fault::internal(error.to_string()))
}

fn attach(f: &Fixture, event: &Event, team: usize) -> Result<(Arc<ParticipantMcp>, Audit)> {
    connect(
        &format!("{}/api", f.host.participant_origin),
        &event.teams[team].key,
    )
}

#[test]
fn an_agent_plays_for_its_own_team_and_leaves_no_secret_in_the_audit() {
    run(async |f| {
        let event = f.event().await?;
        let (first, audit) = attach(f, &event, 0)?;
        let (second, _) = attach(f, &event, 1)?;
        let listed = call(&first, "list_problems", json!({})).await?;
        assert_eq!(listed["data"]["problems"][0]["problemId"], PROBLEM);
        let flag = flag(&f.job(&event, &event.teams[0])?.job_id);
        let submission = |flag: &str| json!({ "problem_id": PROBLEM, "flag": flag, "idempotency_key": "mcp-submission-001" });
        let scored = call(&first, "submit_flag", submission(&flag)).await?;
        assert_eq!(
            (&scored["status"], &scored["data"]["kind"]),
            (&json!(200), &json!("ok"))
        );
        assert_eq!(
            call(&first, "submit_flag", submission(&flag)).await?,
            scored
        );
        assert_eq!(
            call(&first, "submit_flag", submission("x")).await?["status"],
            409
        );
        for (server, entries) in [(&first, 1), (&second, 0)] {
            let events = call(server, "get_score_events", json!({})).await?;
            assert_eq!(
                events["data"]["entries"].as_array().map(Vec::len),
                Some(entries)
            );
        }
        let unknown = call(
            &first,
            "get_problem",
            json!({ "problem_id": "unavailable" }),
        )
        .await?;
        assert_eq!(unknown["status"], 404);

        let organizer = f.session["idToken"].as_str().unwrap_or("").to_owned();
        for key in ["invalid-key", &organizer] {
            let (denied, _) = connect(&format!("{}/api", f.host.participant_origin), key)?;
            assert_eq!(
                call(&denied, "list_problems", json!({})).await?["status"],
                401
            );
        }
        let (wrong, _) = connect(&format!("{}/api", f.host.admin_origin), &event.teams[0].key)?;
        assert_eq!(
            call(&wrong, "list_problems", json!({})).await?["status"],
            404
        );

        let rotate = format!(
            "/api/events/{}/teams/{}/rotate-login-key",
            event.id, event.teams[0].id
        );
        f.admin("POST", &rotate, json!({})).await?;
        assert_eq!(
            call(&first, "list_problems", json!({})).await?["status"],
            401
        );
        let audit = json!(audit.lock().map(|audit| audit.clone()).unwrap_or_default());
        assert!(!audit.to_string().contains(&event.teams[0].key));
        assert!(!audit.to_string().contains(&flag));
        Ok(())
    });
}

/// Serves one canned answer per request; the session exchange always succeeds.
fn misbehaving(answer: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("{error}"));
    let base = format!(
        "http://{}/api",
        listener.local_addr().unwrap_or_else(|e| panic!("{e}"))
    );
    let seen = Arc::<Mutex<Vec<String>>>::default();
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let target = String::from_utf8_lossy(&request[..read]).into_owned();
            let target = target.lines().next().unwrap_or("").to_owned();
            let answer = if target.starts_with("POST /api/portal/session ") {
                let body = json!({ "token": "test-only-session-token", "expiresAt": 4e12 });
                format!("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{body}")
            } else {
                answer.to_owned()
            };
            if let Ok(mut log) = log.lock() {
                log.push(target);
            }
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (base, seen)
}

#[test]
fn denials_redirects_and_invalid_answers_fail_once_without_leaking_credentials() {
    let key = "test-only-redaction-key";
    for (answer, status) in [
        (
            "HTTP/1.1 403 No\r\nconnection: close\r\n\r\ntest-only-redaction-key",
            json!(403),
        ),
        (
            "HTTP/1.1 503 No\r\nconnection: close\r\n\r\nfailed",
            json!(503),
        ),
        (
            "HTTP/1.1 307 Go\r\nlocation: /api/portal/stolen\r\nconnection: close\r\n\r\n",
            json!("transport_error"),
        ),
        (
            "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nnot JSON",
            json!(200),
        ),
    ] {
        let (base, seen) = misbehaving(answer);
        let (server, _) = connect(&base, key).unwrap_or_else(|error| panic!("{error}"));
        let submission = json!({
            "problem_id": "demo", "flag": "x", "idempotency_key": "test-no-retry",
        });
        let (result, failed) = tool(&server, "submit_flag", &submission);
        assert!(failed, "{result}");
        assert_eq!(result["status"], status);
        assert!(!result.to_string().contains(key));
        let seen = seen.lock().map(|seen| seen.clone()).unwrap_or_default();
        assert_eq!(seen.len(), 2, "one exchange and one submission: {seen:?}");
    }
    let echo = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"t\":\"test-only-redaction-key or test-only-session-token\"}";
    let (base, _) = misbehaving(echo);
    let (server, _) = connect(&base, key).unwrap_or_else(|error| panic!("{error}"));
    let (result, failed) = tool(&server, "list_problems", &json!({}));
    assert!(!failed);
    assert_eq!(result["data"]["t"], "[REDACTED] or [REDACTED]");
}

#[test]
fn messages_are_read_line_by_line_and_noise_is_ignored() {
    let (server, _) =
        connect("http://127.0.0.1:1/api", "key").unwrap_or_else(|error| panic!("{error}"));
    let input = "noise\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\"}\n";
    let mut output = Vec::new();
    let served = server.serve(BufReader::new(input.as_bytes()), &mut output);
    assert!(served.is_ok());
    let answer: Value = serde_json::from_slice(&output).unwrap_or_default();
    assert_eq!(answer["id"], 7);
    assert_eq!(answer["result"]["tools"].as_array().map(Vec::len), Some(10));
}
