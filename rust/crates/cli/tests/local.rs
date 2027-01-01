//! The commands other terminals use on a managed host, over its real control endpoint.

mod support;

use std::cell::Cell;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};
use support::{UNKNOWN_KEY, block_on, call, run};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_host::http::transport::{Server, bind, handler, json_reply};
use tenkacloud_host::local::{manage, reset_organizer_key, running, stop, while_stopped};
use tenkacloud_sqlite::LocalDatabase;

fn io(error: std::io::Error) -> Fault {
    Fault::internal(error.to_string())
}

fn temporary() -> Result<tempfile::TempDir> {
    let private = std::fs::Permissions::from_mode(0o700);
    tempfile::Builder::new()
        .permissions(private)
        .tempdir()
        .map_err(io)
}

fn session_file(data: &Path, session: &Value) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    let file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(data.join("local-session.json"));
    file.and_then(|mut file| file.write_all(session.to_string().as_bytes()))
        .map_err(io)
}

fn refusal<T>(result: Result<T>) -> String {
    result
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default()
}

/// Counts what it is asked and always answers `answer`.
async fn impostor(answer: Value) -> Result<(Server, u16, Rc<Cell<usize>>)> {
    let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
    let asked = Rc::new(Cell::new(0));
    let count = Rc::clone(&asked);
    let server = Server::start(
        listener,
        handler(move |_| {
            count.set(count.get() + 1);
            let reply = json_reply(200, &answer);
            async move { Ok(reply) }
        }),
    );
    Ok((server, address.port(), asked))
}

fn login_status(origin: &str, key: &str) -> impl Future<Output = Result<u16>> {
    let (origin, body) = (origin.to_owned(), json!({ "key": key }).to_string());
    async move {
        let headers = [("content-type", "application/json")];
        Ok(call(&origin, "POST", "/api/host/login", &headers, body)
            .await?
            .status)
    }
}

#[test]
fn another_terminal_rotates_the_key_and_stops_the_host() {
    run(async |f| {
        let data = f.data();
        let event = f.event().await?;
        let first_key = f.organizer_key.clone();
        let mut down = None;
        manage(&data, async |lifecycle| {
            f.restart().await?;
            // Nothing to rotate until the host is ready.
            let early = refusal(reset_organizer_key(&data).await);
            assert!(
                early.contains("Could not confirm organizer-key rotation"),
                "{early}"
            );
            let waiting = running(&data).await?.map(|other| other.organizer);
            assert_eq!(waiting, Some(None));
            lifecycle.ready(&f.host);
            // A second start learns where the host is, and changes no key.
            let other = running(&data).await?.and_then(|other| other.organizer);
            assert_eq!(other.as_ref(), Some(&f.host.admin_origin));
            assert_eq!(login_status(&f.host.admin_origin, &first_key).await?, 200);
            let key = reset_organizer_key(&data).await?;
            assert_ne!(key, first_key);
            assert_eq!(login_status(&f.host.admin_origin, &first_key).await?, 401);
            assert_eq!(login_status(&f.host.admin_origin, &key).await?, 200);
            f.sign_in(&event.teams[0].key).await?;

            let second = refusal(manage(&data, async |_| Ok(())).await);
            assert!(second.contains("run tenkacloud down"), "{second}");
            let clearing = refusal(while_stopped(&data, async |_| Ok(())).await);
            assert!(clearing.contains("The local host is running"), "{clearing}");
            assert!(!lifecycle.stop().requested());
            let other = data.clone();
            down = Some(tokio::task::spawn_local(async move { stop(&other).await }));
            lifecycle.stop().wait().await;
            f.host.stop(true).await
        })
        .await?;
        let Some(down) = down else {
            fail!("The host was not stopped.")
        };
        let message = down
            .await
            .map_err(|error| Fault::internal(error.to_string()))??;
        assert_eq!(
            message,
            "Local host stopped. Event data and stopped Docker runtime data are retained."
        );
        // The environments are paused with their data, not removed.
        assert!(f.exercises.stops.borrow().is_empty());
        assert!(!data.join("local-session.json").exists());

        assert!(
            stop(&data)
                .await?
                .contains("No managed local host is running")
        );
        assert!(running(&data).await?.is_none());
        let recovered = reset_organizer_key(&data).await?;
        f.restart().await?;
        assert_eq!(login_status(&f.host.admin_origin, &recovered).await?, 200);
        f.sign_in(&event.teams[0].key).await?;
        Ok(())
    });
}

#[test]
fn a_failed_shutdown_is_reported_to_the_terminal_that_asked() {
    block_on(async {
        let data = temporary()?;
        let path = data.path().to_owned();
        let mut down = None;
        let ended = manage(data.path(), async |lifecycle| {
            down = Some(tokio::task::spawn_local(async move { stop(&path).await }));
            lifecycle.stop().wait().await;
            fail!("1 owned Docker jobs are not confirmed stopped");
        });
        let ended = refusal(ended.await);
        assert_eq!(ended, "1 owned Docker jobs are not confirmed stopped");
        let Some(down) = down else {
            fail!("The host was not stopped.")
        };
        let reported = refusal(
            down.await
                .map_err(|error| Fault::internal(error.to_string()))?,
        );
        assert_eq!(
            reported,
            "Local shutdown reported a failure. Retained data was not reset.\n1 owned Docker jobs are not confirmed stopped"
        );
        Ok(())
    });
}

#[test]
fn a_link_on_the_way_to_the_data_is_followed_once() {
    block_on(async {
        let place = temporary()?;
        let real = place.path().canonicalize().map_err(io)?.join("real");
        std::fs::create_dir(&real).map_err(io)?;
        let link = place.path().join("link");
        symlink(&real, &link).map_err(io)?;
        manage(&link.join("host"), async |lifecycle| {
            assert_eq!(lifecycle.directory(), real.join("host"));
            Ok(())
        })
        .await
    });
}

#[test]
fn control_requests_need_the_token_and_the_same_directory() {
    run(async |f| {
        let data = f.data();
        manage(&data, async |lifecycle| {
            let session = std::fs::read(data.join("local-session.json")).map_err(io)?;
            let session: Value = serde_json::from_slice(&session).unwrap_or_default();
            let origin = format!("http://127.0.0.1:{}", session["port"]);
            let token = format!("Bearer {}", session["token"].as_str().unwrap_or(""));
            let wrong = format!("Bearer {UNKNOWN_KEY}");
            for (authorization, directory, status) in [
                ("", "", 403),
                (&wrong, "", 403),
                (&token, "%2Felsewhere", 409),
            ] {
                let headers = [
                    ("authorization", authorization),
                    ("x-tenkacloud-data-directory", directory),
                ];
                let answer = call(&origin, "POST", "/down", &headers, "").await?;
                assert_eq!(answer.status, status);
            }
            assert!(!lifecycle.stop().requested());
            Ok(())
        })
        .await
    });
}

#[test]
fn down_never_trusts_a_different_controller_or_signals_its_process() {
    block_on(async {
        let data = temporary()?;
        std::fs::write(data.path().join("retained-data"), "keep").map_err(io)?;
        let (server, port, _) = impostor(json!({ "sessionId": UNKNOWN_KEY, "code": 0 })).await?;
        let session = json!({
            "protocol": 2, "pid": std::process::id(), "port": port,
            "token": UNKNOWN_KEY, "sessionId": UNKNOWN_KEY.replace('A', "B"),
        });
        session_file(data.path(), &session)?;
        assert!(refusal(stop(data.path()).await).contains("no PID was signalled"));
        assert!(running(data.path()).await?.is_none());
        let kept = std::fs::read_to_string(data.path().join("local-session.json")).map_err(io)?;
        assert_eq!(kept, session.to_string());
        assert!(data.path().join("retained-data").exists());
        server.close().await;
        Ok(())
    });
}

#[test]
fn down_removes_the_record_of_a_dead_owner_only() {
    block_on(async {
        let data = temporary()?;
        std::fs::write(data.path().join("retained-data"), "keep").map_err(io)?;
        let mut child = std::process::Command::new("true").spawn().map_err(io)?;
        let pid = child.id();
        child.wait().map_err(io)?;
        let session = json!({
            "pid": pid, "port": 65530, "token": UNKNOWN_KEY, "sessionId": UNKNOWN_KEY,
        });
        session_file(data.path(), &session)?;
        assert!(stop(data.path()).await?.contains("already stopped"));
        assert!(!data.path().join("local-session.json").exists());
        assert!(data.path().join("retained-data").exists());
        Ok(())
    });
}

#[test]
fn key_recovery_leaves_absent_or_unrelated_state_unchanged() {
    block_on(async {
        let data = temporary()?;
        let database = data.path().join("hosting.sqlite");
        let absent = refusal(reset_organizer_key(&data.path().join("absent")).await);
        assert!(absent.contains("No existing local host state"), "{absent}");
        assert!(!data.path().join("absent").exists());
        let empty = refusal(reset_organizer_key(data.path()).await);
        assert!(empty.contains("No existing local host database"), "{empty}");
        let unrelated = LocalDatabase::open(&database)?;
        unrelated
            .exec("CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES ('retain');")?;
        unrelated.close()?;
        let before = std::fs::read(&database).map_err(io)?;
        let refused = refusal(reset_organizer_key(data.path()).await);
        assert!(refused.contains("not an existing TenkaCloud"), "{refused}");
        assert_eq!(std::fs::read(&database).map_err(io)?, before);
        assert!(!data.path().join("local-launcher.sqlite").exists());
        assert!(!data.path().join("host-key").exists());
        Ok(())
    });
}

#[test]
fn controllers_of_an_older_protocol_are_never_asked() {
    block_on(async {
        let data = temporary()?;
        let database = LocalDatabase::open(&data.path().join("hosting.sqlite"))?;
        database.exec(
            "CREATE TABLE host_schema(version INTEGER); INSERT INTO host_schema VALUES (5);",
        )?;
        database.close()?;
        let (server, port, asked) = impostor(json!({})).await?;
        let session = json!({
            "pid": std::process::id(), "port": port,
            "token": UNKNOWN_KEY, "sessionId": UNKNOWN_KEY,
        });
        session_file(data.path(), &session)?;
        for refused in [
            refusal(reset_organizer_key(data.path()).await),
            refusal(stop(data.path()).await),
        ] {
            assert!(refused.contains("original terminal"), "{refused}");
        }
        assert_eq!(asked.get(), 0);
        server.close().await;
        Ok(())
    });
}
