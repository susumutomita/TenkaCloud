//! The HTTP protocol of a libSQL server, against a double of one and, on demand, a real one:
//! `TENKACLOUD_SQLD=/path/to/sqld cargo test -p tenkacloud-replica --test turso -- --ignored`

mod contract;

use contract::contract;
use std::rc::Rc;
use tenkacloud_core::error::Result;
use tenkacloud_replica::{Remote, RemoteFault, Statement};
#[path = "support/turso.rs"]
mod fixture;
use fixture::*;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_replica::Turso;
/// A real server, ended with the test.
struct Sqld {
    process: Child,
    address: String,
    _files: tempfile::TempDir,
}

impl Drop for Sqld {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Sqld {
    async fn start() -> Self {
        let binary = std::env::var("TENKACLOUD_SQLD").expect("TENKACLOUD_SQLD names no sqld");
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let files = tempfile::tempdir().expect("directory");
        let process = Command::new(binary)
            .args(["--no-welcome", "--http-listen-addr"])
            .arg(format!("127.0.0.1:{port}"))
            .arg("--db-path")
            .arg(files.path().join("data"))
            // Less than what the test asks for at once, so that some of it has to wait.
            .env("SQLD_MAX_TOTAL_RESPONSE_SIZE", "20MB")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("sqld");
        let server = Self {
            process,
            address: format!("http://127.0.0.1:{port}"),
            _files: files,
        };
        let remote = server.remote();
        for _ in 0..200 {
            if remote
                .batch(vec![Statement::new("SELECT 1", &[])])
                .await
                .is_ok()
            {
                return server;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("sqld did not become ready");
    }
    fn remote(&self) -> Turso {
        Turso::new(Rc::new(DirectTransport::new()), &self.address, None).expect("address")
    }
}

#[tokio::test]
async fn organizations_live_behind_the_protocol() -> Result<()> {
    let server = Server::new()?;
    contract(|| Ok(Rc::new(double(&server)?))).await
}

#[tokio::test]
#[ignore = "needs TENKACLOUD_SQLD, the path of an sqld"]
async fn organizations_live_on_a_real_server() -> Result<()> {
    let server = Sqld::start().await;
    contract(|| Ok(Rc::new(server.remote()))).await
}

/// What a real server says when nobody lets go of the lock is not a refusal.
#[tokio::test(start_paused = true)]
async fn only_a_refused_statement_is_final() -> Result<()> {
    let server = Server::new()?;
    let remote = double(&server)?;
    let begin = |sql, code| Instead::Error { sql, code };
    let cases = [
        (Instead::Status(401), Some(true)),
        (Instead::Status(404), Some(true)),
        (Instead::Status(408), Some(false)),
        (Instead::Status(429), Some(false)),
        (Instead::Status(502), Some(false)),
        (Instead::Silence, Some(false)),
        (Instead::Lost, Some(false)),
        (begin("BEGIN", "SQLITE_BUSY"), Some(false)),
        (begin("COMMIT", "SQLITE_FULL"), Some(false)),
        (begin("SELECT", "SQLITE_BUSY_SNAPSHOT"), Some(false)),
        (begin("SELECT", "SQLITE_ERROR"), Some(true)),
        (begin("nothing", ""), None),
    ];
    for (index, (instead, refused)) in cases.into_iter().enumerate() {
        server.instead.replace(Some(instead));
        let answer = remote.batch(vec![Statement::new("SELECT 1", &[])]).await;
        let found = match &answer {
            Ok(_) => None,
            Err(RemoteFault::Refused(..)) => Some(true),
            Err(RemoteFault::Unknown(_)) => Some(false),
        };
        assert_eq!(found, refused, "case {index}: {answer:?}");
        assert!(!format!("{answer:?}").contains("secret"), "{answer:?}");
    }
    Ok(())
}

/// A server sends only so much to everybody at once, and says no to the others.
#[tokio::test(start_paused = true)]
async fn a_read_waits_until_the_server_has_room() -> Result<()> {
    let server = Server::new()?;
    let remote = double(&server)?;
    let ask = async |crowded, sql: &str| {
        server.crowded.set(crowded);
        server.asked.set(0);
        let answer = remote.batch(vec![Statement::new(sql, &[])]).await;
        let unknown = matches!(answer, Err(RemoteFault::Unknown(_)));
        assert_eq!(answer.is_ok(), !unknown, "{answer:?}");
        (answer.is_ok(), server.asked.get())
    };
    assert_eq!(ask(3, "SELECT 1").await, (true, 4));
    assert_eq!(ask(100, "SELECT 1").await, (false, 7));
    // What became of a write has to be found out before it is repeated.
    let write = "CREATE TABLE IF NOT EXISTS once(id TEXT) STRICT";
    assert_eq!(ask(1, write).await, (false, 1));
    assert_eq!(ask(0, write).await, (true, 1));
    Ok(())
}

#[test]
fn only_an_encrypted_or_local_address_is_used() {
    let usable = |address: &str| Turso::new(Rc::new(DirectTransport::new()), address, None).is_ok();
    for address in [
        "libsql://db.turso.io",
        "https://db.turso.io/",
        "http://127.0.0.1:8080",
    ] {
        assert!(usable(address), "{address}");
    }
    for address in [
        "http://db.turso.io",
        "libsql://user:secret@db.turso.io",
        "https://db.turso.io/path",
        "https://db.turso.io/?tls=0",
        "wss://db.turso.io",
        "db.turso.io",
        "",
    ] {
        assert!(!usable(address), "{address}");
    }
}
