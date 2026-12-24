//! Exercise gateways: one-use handoffs, team separation and the fixed port of each slot.

mod support;

use std::time::Duration;

use serde_json::{Value, json};
use support::{call, run};
use tenkacloud_core::error::Fault;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

fn port(origin: &str) -> Option<u16> {
    Url::parse(origin).ok()?.port()
}

#[test]
fn handoffs_are_one_use_private_and_revoked_by_key_rotation() {
    run(async |f| {
        let event = f.event().await?;
        let [a, b] = &event.teams[..] else {
            panic!("two teams")
        };
        let (own, other) = (f.open_exercise(a).await?, f.open_exercise(b).await?);
        let cookie = [("cookie", own.cookie.as_str())];
        assert_eq!(
            call(&own.origin, "GET", &own.link, &[], "").await?.status,
            401
        );
        assert_eq!(
            call(&other.origin, "GET", "/", &cookie, "").await?.status,
            401
        );
        assert_eq!(
            call(&own.origin, "GET", "/verify", &cookie, "")
                .await?
                .status,
            404
        );
        // A `no-referrer` document makes browsers send `Origin: null` on the exercise's own form,
        // which the same-origin gate would refuse.
        let page = call(&own.origin, "GET", "/", &cookie, "").await?;
        assert_eq!(
            (page.status, page.header("referrer-policy")),
            (200, "same-origin")
        );
        let forged = [cookie[0], ("origin", f.host.participant_origin.as_str())];
        assert_eq!(
            call(&own.origin, "POST", "/login", &forged, "a=1")
                .await?
                .status,
            403
        );

        let rotate = format!("/api/events/{}/teams/{}/rotate-login-key", event.id, a.id);
        assert_eq!(f.admin("POST", &rotate, json!({})).await?.status, 200);
        let old = f.play(a, "GET", "/api/portal/me", Value::Null).await?;
        assert_eq!(old.status, 401);
        assert_eq!(
            call(&own.origin, "GET", "/", &cookie, "").await?.status,
            401
        );
        Ok(())
    });
}

#[test]
fn teammates_get_independent_links() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let (first, second) = tokio::join!(f.link(team), f.link(team));
        let (first, second) = (first?, second?);
        assert_ne!(first, second);
        for link in [first, second] {
            let origin = Url::parse(&link).map_err(|error| Fault::internal(error.to_string()))?;
            let origin = origin.origin().ascii_serialization();
            assert_eq!(call(&origin, "GET", &link, &[], "").await?.status, 303);
        }
        Ok(())
    });
}

#[test]
fn gateways_use_the_port_of_their_slot_and_skip_ports_held_elsewhere() {
    run(async |f| {
        let start = f.gateway_ports.start;
        let blocker = TcpListener::bind(("127.0.0.1", start)).await;
        let blocker = blocker.map_err(|error| Fault::internal(error.to_string()))?;
        let event = f.event().await?;
        let detail = f
            .admin("GET", &format!("/api/events/{}", event.id), Value::Null)
            .await?;
        let detail = detail.json();
        for team in &event.teams {
            let job = f.job(&event, team)?;
            let expected = i64::from(start) + job.offset / 1000 - 1;
            assert!(
                expected > i64::from(start),
                "The occupied first port is skipped."
            );
            let deployments = detail["deploymentsByProblem"][support::PROBLEM].as_array();
            let reported = deployments
                .into_iter()
                .flatten()
                .find(|entry| entry["jobId"] == job.job_id);
            assert_eq!(
                reported.map(|entry| &entry["gatewayPort"]),
                Some(&json!(expected))
            );
            let opened = f.open_exercise(team).await?;
            assert_eq!(port(&opened.origin).map(i64::from), Some(expected));
        }
        drop(blocker);
        Ok(())
    });
}

#[test]
fn an_environment_under_an_operation_is_not_handed_out_and_its_gateway_closes() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let job = f.job(&event, team)?.job_id;
        let opened = f.open_exercise(team).await?;
        f.exercises.delay.set(Duration::from_millis(400));
        let path = format!("/api/events/{}/deployments/{job}/stop", event.id);
        assert_eq!(f.admin("POST", &path, json!({})).await?.status, 202);
        // While the stop is still running, a portal poll must not reopen the gateway.
        let during = f.play(team, "GET", "/api/portal/me", Value::Null).await?;
        assert_eq!(during.json()["problems"][0]["stackOutputs"], json!({}));
        assert!(call(&opened.origin, "GET", "/", &[], "").await.is_err());
        f.drain().await?;
        assert_eq!(f.store().job(&job)?.status.as_str(), "STOPPED");
        Ok(())
    });
}

#[test]
fn a_moved_environment_gets_a_new_gateway() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let before = f.open_exercise(team).await?;
        let cookie = [("cookie", before.cookie.as_str())];
        let mut job = f.job(&event, team)?;
        job.offset = 20_000;
        f.store().put_job(&job)?;
        assert_eq!(
            call(&before.origin, "GET", "/", &cookie, "").await?.status,
            409
        );
        let after = f.open_exercise(team).await?;
        assert_eq!(port(&after.origin), Some(f.gateway_ports.start + 19));
        assert!(call(&before.origin, "GET", "/", &[], "").await.is_err());
        Ok(())
    });
}

#[test]
fn a_gateway_authorizes_again_after_reading_the_body() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let opened = f.open_exercise(team).await?;
        let io = |error: std::io::Error| Fault::internal(error.to_string());
        let host = opened.origin.trim_start_matches("http://");
        let mut socket = TcpStream::connect(host).await.map_err(io)?;
        let (first, rest) = ("username=admin%27+--", "&password=x");
        let head = format!(
            "POST /login HTTP/1.1\r\nHost: {host}\r\nCookie: {}\r\nOrigin: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}",
            opened.cookie,
            opened.origin,
            first.len() + rest.len()
        );
        socket.write_all(head.as_bytes()).await.map_err(io)?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The team key is rotated while the body is still arriving.
        let rotate = format!(
            "/api/events/{}/teams/{}/rotate-login-key",
            event.id, team.id
        );
        assert_eq!(f.admin("POST", &rotate, json!({})).await?.status, 200);
        socket.write_all(rest.as_bytes()).await.map_err(io)?;
        let mut answer = String::new();
        socket.read_to_string(&mut answer).await.map_err(io)?;
        assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
        Ok(())
    });
}
