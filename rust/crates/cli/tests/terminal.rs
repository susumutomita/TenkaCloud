//! Participant shells over real WebSockets.

mod support;

use std::rc::Rc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{Event, Fixture, PROBLEM, Shell, Team, run, until};
use tenkacloud_core::error::{Fault, Result};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{WebSocketStream, client_async};

type Socket = WebSocketStream<TcpStream>;

async fn ticket(f: &Fixture, team: &Team) -> Result<String> {
    let path = format!("/api/portal/me/problems/{PROBLEM}/terminal-handoff");
    let issued = f.play(team, "POST", &path, json!({})).await?;
    assert_eq!(issued.status, 200, "{}", issued.text());
    Ok(issued.json()["ticket"].as_str().unwrap_or("").to_owned())
}

/// `None` when the host refuses the handshake.
async fn connect(origin: &str, ticket: &str, sent: Option<&str>) -> Result<Option<Socket>> {
    let fault = |error: &dyn std::fmt::Display| Fault::internal(error.to_string());
    let host = origin.trim_start_matches("http://");
    let url = format!("ws://{host}/api/portal/me/problems/{PROBLEM}/terminal?ticket={ticket}");
    let mut request = url.into_client_request().map_err(|error| fault(&error))?;
    if let Some(origin) = sent {
        let origin = origin.parse().map_err(|_| Fault::internal("origin"))?;
        request.headers_mut().insert("origin", origin);
    }
    let stream = TcpStream::connect(host)
        .await
        .map_err(|error| fault(&error))?;
    Ok(client_async(request, stream)
        .await
        .ok()
        .map(|(socket, _)| socket))
}

async fn open(f: &Fixture, team: &Team) -> Result<Socket> {
    let origin = &f.host.participant_origin;
    let ticket = ticket(f, team).await?;
    let socket = connect(origin, &ticket, Some(origin)).await?;
    socket.ok_or_else(|| Fault::internal("The terminal was refused."))
}

async fn send(socket: &mut Socket, message: Value) -> Result<()> {
    let sent = socket.send(Message::text(message.to_string())).await;
    sent.map_err(|error| Fault::internal(error.to_string()))
}

/// Everything until the host closes the socket.
async fn rest(socket: &mut Socket) -> Vec<Value> {
    let mut frames = Vec::new();
    while let Some(Ok(message)) = socket.next().await {
        if let Message::Text(text) = message {
            frames.push(serde_json::from_str(&text).unwrap_or_default());
        }
    }
    frames
}

async fn output(socket: &mut Socket, length: usize) -> String {
    let mut output = String::new();
    while output.len() < length {
        let Some(Ok(message)) = socket.next().await else {
            break;
        };
        if let Message::Text(text) = message {
            let frame: Value = serde_json::from_str(&text).unwrap_or_default();
            output.push_str(frame["data"].as_str().unwrap_or(""));
        }
    }
    output
}

fn shell(f: &Fixture, index: usize) -> Rc<Shell> {
    Rc::clone(&f.exercises.shells.borrow()[index])
}

fn shells(f: &Fixture) -> usize {
    f.exercises.shells.borrow().len()
}

#[test]
fn a_ticket_opens_one_shell_for_its_own_team_on_the_participant_origin_only() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let origin = f.host.participant_origin.clone();
        let ticket = ticket(f, team).await?;
        for (listener, sent) in [
            (&origin, Some("http://other.example")),
            (&origin, None),
            (&f.host.admin_origin, Some(f.host.admin_origin.as_str())),
        ] {
            assert!(connect(listener, &ticket, sent).await?.is_none());
        }
        let socket = connect(&origin, &ticket, Some(&origin)).await?;
        let Some(mut socket) = socket else {
            panic!("the ticket is unused")
        };
        until(|| shells(f) == 1).await;
        assert_eq!(shell(f, 0).job.team_id, team.id);
        let paste = format!("{}\n", "x".repeat(256 * 1024));
        send(&mut socket, json!({ "type": "input", "data": paste })).await?;
        assert_eq!(output(&mut socket, paste.len()).await, paste);
        assert_eq!(*shell(f, 0).writes.borrow(), [paste]);
        send(
            &mut socket,
            json!({ "type": "resize", "cols": 120, "rows": 42 }),
        )
        .await?;
        until(|| *shell(f, 0).resizes.borrow() == [(120, 42)]).await;
        assert!(
            connect(&origin, &ticket, Some(&origin)).await?.is_none(),
            "used"
        );
        drop(socket);
        until(|| shell(f, 0).kills.get() == 1).await;
        Ok(())
    });
}

#[test]
fn losing_access_closes_only_that_teams_shell() {
    run(async |f| {
        let event = f.event().await?;
        let [a, b] = &event.teams[..] else {
            panic!("two teams")
        };
        let mut own = open(f, a).await?;
        let mut other = open(f, b).await?;
        until(|| shells(f) == 2).await;
        let mut team = f.store().team(&a.id)?;
        team.login_key = "rotated-key".into();
        f.store().put_team(&team)?;
        let frames = rest(&mut own).await;
        assert!(
            frames.iter().any(|frame| frame["type"] == "exit"),
            "{frames:?}"
        );
        until(|| shell(f, 0).kills.get() == 1).await;
        assert_eq!(shell(f, 1).kills.get(), 0);
        send(
            &mut other,
            json!({ "type": "input", "data": "still beta\n" }),
        )
        .await?;
        assert_eq!(output(&mut other, 11).await, "still beta\n");
        Ok(())
    });
}

#[test]
fn a_shell_ends_with_its_event_environment_or_lease() {
    let changes: [fn(&Fixture, &Event) -> Result<()>; 3] = [
        |f, event| {
            let mut stored = f.store().event(&event.id)?;
            stored.scoring_locked = true;
            f.store().put_event(&stored)
        },
        |f, event| {
            let mut job = f.job(event, &event.teams[0])?;
            job.unit = Some("replacement".into());
            f.store().put_job(&job)
        },
        |f, _| {
            f.advance(8 * 60 * 60_000 + 1);
            Ok(())
        },
    ];
    for change in changes {
        run(async |f| {
            let event = f.event().await?;
            let mut socket = open(f, &event.teams[0]).await?;
            until(|| shells(f) == 1).await;
            change(f, &event)?;
            let frames = rest(&mut socket).await;
            assert!(
                frames.iter().any(|frame| frame["type"] == "exit"),
                "{frames:?}"
            );
            until(|| shell(f, 0).kills.get() == 1).await;
            Ok(())
        });
    }
}

#[test]
fn a_pause_does_not_end_a_shell_and_its_limit_says_so() {
    run(async |f| {
        let event = f.event().await?;
        let mut socket = open(f, &event.teams[0]).await?;
        until(|| shells(f) == 1).await;
        // Somebody waits in it for an outage.
        f.advance(20 * 60_000);
        send(
            &mut socket,
            json!({ "type": "input", "data": "still here" }),
        )
        .await?;
        assert_eq!(output(&mut socket, 10).await, "still here");
        f.advance(8 * 60 * 60_000);
        let frames = rest(&mut socket).await;
        let end = json!({ "type": "exit", "code": null, "reason": "expired" });
        assert!(frames.contains(&end), "{frames:?}");
        Ok(())
    });
}

#[test]
fn shells_are_bounded_and_malformed_frames_end_them() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let mut sockets = Vec::new();
        for _ in 0..5 {
            sockets.push(open(f, team).await?);
        }
        let refused = json!({ "type": "exit", "code": null, "reason": "too_many_sessions" });
        assert!(rest(&mut sockets[4]).await.contains(&refused));
        assert_eq!(shells(f), 4);
        let malformed = [
            Message::text("invalid JSON"),
            Message::binary(b"binary input".to_vec()),
            Message::text("x".repeat(1024 * 1024 + 1)),
        ];
        for (index, frame) in malformed.into_iter().enumerate() {
            // The host may close before an oversized frame was written completely.
            let _ = sockets[index].send(frame).await;
            rest(&mut sockets[index]).await;
            until(|| shell(f, index).kills.get() == 1).await;
        }
        assert_eq!(shell(f, 3).kills.get(), 0);
        f.host.stop(false).await?;
        rest(&mut sockets[3]).await;
        assert_eq!(shell(f, 3).kills.get(), 1);
        Ok(())
    });
}

#[test]
fn input_waits_for_the_shell_and_a_change_while_opening_prevents_it() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let opening = Rc::new(Notify::new());
        *f.exercises.opening.borrow_mut() = Some(Rc::clone(&opening));
        let mut socket = open(f, team).await?;
        send(&mut socket, json!({ "type": "input", "data": "queued\n" })).await?;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert_eq!(shells(f), 0);
        opening.notify_one();
        assert_eq!(output(&mut socket, 7).await, "queued\n");
        drop(socket);
        let mut late = open(f, team).await?;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let mut job = f.job(&event, team)?;
        job.deployed_at = Some(999);
        f.store().put_job(&job)?;
        opening.notify_one();
        rest(&mut late).await;
        assert_eq!(shells(f), 1);
        Ok(())
    });
}
