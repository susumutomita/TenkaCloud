//! The HTTP protocol of a libSQL server, against a double of one and, on demand, a real one:
//! `TENKACLOUD_SQLD=/path/to/sqld cargo test -p tenkacloud-replica --test turso -- --ignored`

use std::cell::{Cell, RefCell};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::{LocalBoxFuture, join_all};
use serde_json::{Value, json};
use tenkacloud_core::db::{SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{fail, params};
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_replica::{
    Effects, Remote, RemoteFault, Replica, Statement, Turso, Work, create_organization, serve,
};
use tenkacloud_sqlite::LocalDatabase;

const TOKEN: &str = "fixture-token";

/// Answers as `sqld` does.
struct Server {
    database: LocalDatabase,
    /// What the next request gets instead of an answer.
    instead: RefCell<Option<Instead>>,
    /// How many requests it has no room for.
    crowded: Cell<usize>,
    asked: Cell<usize>,
}

enum Instead {
    Status(u16),
    Silence,
    Lost,
    Error {
        sql: &'static str,
        code: &'static str,
    },
}

impl Server {
    fn new() -> Result<Rc<Self>> {
        Ok(Rc::new(Self {
            database: LocalDatabase::memory()?,
            instead: RefCell::default(),
            crowded: Cell::default(),
            asked: Cell::default(),
        }))
    }

    fn holds(condition: &Value, results: &[Value]) -> bool {
        match condition["type"].as_str() {
            None => true,
            Some("ok") => {
                let step = condition["step"].as_u64().expect("step") as usize;
                !results[step].is_null()
            }
            Some("not") => !Self::holds(&condition["cond"], results),
            Some("and") => {
                let conditions = condition["conds"].as_array().expect("conditions");
                conditions.iter().all(|each| Self::holds(each, results))
            }
            other => panic!("unexpected condition {other:?}"),
        }
    }

    fn execute(&self, statement: &Value) -> Result<Value> {
        let sql = statement["sql"].as_str().expect("sql");
        if let Some(Instead::Error { sql: failing, code }) = &*self.instead.borrow()
            && sql.starts_with(failing)
        {
            fail!("{code}");
        }
        let values = statement["args"].as_array().expect("args").iter();
        let values = values.map(|value| match value["type"].as_str().expect("type") {
            "null" => SqlValue::Null,
            "integer" => value["value"]
                .as_str()
                .expect("digits")
                .parse::<i64>()
                .expect("i64")
                .into(),
            "text" => value["value"].as_str().expect("text").into(),
            other => panic!("unexpected {other}"),
        });
        let rows = self.database.query(sql, &values.collect::<Vec<_>>())?;
        let value = |value: &SqlValue| match value {
            SqlValue::Null => json!({ "type": "null" }),
            SqlValue::Integer(value) => json!({ "type": "integer", "value": value.to_string() }),
            SqlValue::Text(value) => json!({ "type": "text", "value": value }),
        };
        let rows: Vec<Vec<Value>> = rows
            .iter()
            .map(|row| row.iter().map(value).collect())
            .collect();
        Ok(json!({ "cols": [], "rows": rows, "affected_row_count": 0, "last_insert_rowid": null }))
    }
}

#[async_trait(?Send)]
impl Transport for Server {
    async fn send(&self, request: Request) -> Result<Response> {
        assert_eq!(request.url.as_str(), "https://db.example.test/v2/pipeline");
        assert_eq!(
            request.header_value("authorization"),
            Some("Bearer fixture-token")
        );
        let instead = self
            .instead
            .borrow_mut()
            .take_if(|instead| !matches!(instead, Instead::Error { .. }));
        match instead {
            Some(Instead::Status(status)) => return Ok(Response::new(status, "secret detail")),
            Some(Instead::Silence) => std::future::pending().await,
            Some(Instead::Lost) => fail!("connection reset"),
            _ => {}
        }
        self.asked.set(self.asked.get() + 1);
        if let Some(left) = self.crowded.get().checked_sub(1) {
            self.crowded.set(left);
            let error = json!({ "message": "Response is too large", "code": "RESPONSE_TOO_LARGE" });
            let batch = json!({ "type": "error", "error": error });
            return Ok(Response::new(
                200,
                json!({ "results": [batch] }).to_string(),
            ));
        }
        let body: Value = serde_json::from_slice(&request.body)?;
        assert_eq!(body["requests"][1]["type"], "close");
        let (mut results, mut errors) = (Vec::new(), Vec::new());
        for step in body["requests"][0]["batch"]["steps"]
            .as_array()
            .expect("steps")
        {
            let (result, error) = if !Self::holds(&step["condition"], &results) {
                (Value::Null, Value::Null)
            } else {
                match self.execute(&step["stmt"]) {
                    Ok(result) => (result, Value::Null),
                    Err(error) => {
                        let code = error.to_string();
                        (Value::Null, json!({ "message": "refused", "code": code }))
                    }
                }
            };
            results.push(result);
            errors.push(error);
        }
        let result = json!({ "step_results": results, "step_errors": errors });
        let batch = json!({ "type": "ok", "response": { "type": "batch", "result": result } });
        let close = json!({ "type": "ok", "response": { "type": "close" } });
        let answer = json!({ "baton": null, "base_url": null, "results": [batch, close] });
        Ok(Response::new(200, answer.to_string()))
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

fn double(server: &Rc<Server>) -> Result<Turso> {
    let transport = Rc::clone(server) as _;
    Turso::new(transport, "libsql://db.example.test", Some(TOKEN))
}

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

struct Machine;

impl Platform for Machine {
    fn now(&self) -> i64 {
        0
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).expect("random bytes");
    }
    fn log(&self, _message: &str) {}
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

fn host(remote: Turso) -> Result<Work> {
    let replica = Replica::new(Rc::new(remote), Rc::new(Machine), "acme", |database| {
        database.exec("CREATE TABLE host_notes(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT")
    })?;
    Ok(Work {
        replica: Rc::new(replica),
        effects: Rc::new(Effects::default()),
        lease: None,
        start: Rc::new(|_| panic!("nothing to start")),
    })
}

async fn run(work: &Work, sql: &str, values: &[SqlValue]) -> Result<Vec<Vec<SqlValue>>> {
    let make = || -> LocalBoxFuture<'_, _> {
        Box::pin(async { work.replica.database().query(sql, values) })
    };
    serve(work, false, make).await?
}

const COUNT: &str = "SELECT count(*),sum(length(body)) FROM host_notes";

/// What the replica relies on, whichever server answers.
async fn contract(connect: impl Fn() -> Result<Turso>) -> Result<()> {
    let remote = connect()?;
    let ask = async |sql: &str, values: &[SqlValue]| {
        remote.batch(vec![Statement::new(sql, values)]).await
    };
    let odd = "引用 \" ' \\ \n \u{1f600}";
    let values = params![i64::MIN, i64::MAX, odd, SqlValue::Null];
    let answer = ask("SELECT ?,?,?,?", values)
        .await
        .map_err(tenkacloud_core::error::Fault::from)?;
    assert_eq!(answer, [[values.to_vec()]]);

    create_organization(&remote, "acme").await?;
    let organizations = "SELECT count(*) FROM tenkacloud_organizations";
    let refused = remote
        .batch(vec![
            Statement::new(
                "INSERT INTO tenkacloud_organizations(id,schema,base,generation,writers,due,holder,held_until)
                 VALUES('other',5,0,0,'',0,'',0)",
                &[],
            ),
            Statement::new("UPDATE tenkacloud_organizations SET generation=NULL", &[]),
        ])
        .await;
    assert!(
        matches!(&refused, Err(RemoteFault::Refused(_, instead)) if instead.is_empty()),
        "{refused:?}"
    );
    let count = ask(organizations, &[]).await.expect("count");
    assert_eq!(count[0][0], params![1_i64]);
    // With the refusal comes what holds instead, and nothing otherwise.
    for (own, answered) in [(None, false), (Some(0), true)] {
        let own = own.map_or(SqlValue::Null, SqlValue::Integer);
        let write = "UPDATE tenkacloud_organizations SET generation=? RETURNING generation";
        let write = vec![Statement::new(write, &[own])];
        let read = vec![
            Statement::new(organizations, &[]),
            Statement::new("SELECT 'read'", &[]),
        ];
        let found = match remote.batch_or(write, read).await {
            Ok(rows) => (true, rows),
            Err(RemoteFault::Refused(_, rows)) => (false, rows),
            Err(unknown) => return Err(unknown.into()),
        };
        let expected = if answered {
            vec![vec![params![0_i64].to_vec()]]
        } else {
            vec![
                vec![params![1_i64].to_vec()],
                vec![params!["read"].to_vec()],
            ]
        };
        assert_eq!(found, (answered, expected));
    }

    // Several processes write at once; everything is kept, and larger than any single answer.
    let first = host(connect()?)?;
    let second = host(connect()?)?;
    let insert = "INSERT INTO host_notes VALUES(?,?)";
    // A Battle's state may be this large (4 MiB), and mostly quotes.
    let large = format!("[{}0]", "\"x\",".repeat(1024 * 1024 - 1));
    for index in 0..4_i64 {
        run(&first, insert, params![format!("large-{index}"), &large]).await?;
    }
    let small = (0..20_i64).map(|index| {
        let work = if index % 2 == 0 { &first } else { &second };
        async move { run(work, insert, params![format!("small-{index}"), "note"]).await }
    });
    for written in join_all(small).await {
        written?;
    }
    run(&second, "DELETE FROM host_notes WHERE id='large-0'", &[]).await?;
    let third = host(connect()?)?;
    for work in [&first, &second, &third] {
        let row = &run(work, COUNT, &[]).await?[0];
        assert_eq!(integer(row, 0)?, 23);
        assert_eq!(integer(row, 1)?, 3 * large.len() as i64 + 80);
    }
    let last = run(
        &third,
        "SELECT body FROM host_notes WHERE id='large-3'",
        &[],
    )
    .await?;
    assert!(text(&last[0], 0)? == large);

    // What cannot be stored is refused whole.
    let huge = format!("[{}0]", "\"x\",".repeat(1_250_000));
    let refused = run(&third, "UPDATE host_notes SET body=?", params![huge]).await;
    let refused = refused.expect_err("too large");
    let refused = refused.host_error().expect("a refusal");
    assert_eq!((refused.status, &*refused.kind), (507, "state_over_budget"));
    assert_eq!(integer(&run(&third, COUNT, &[]).await?[0], 0)?, 23);

    // Text comes back as it was, whether it looks like JSON or not.
    let texts = [
        "",
        "null",
        "1",
        "\"quoted\"",
        "{",
        "{}",
        " {}",
        "{} ",
        "[1,2.50]",
        "{\"a\": 1e2 }",
        "[1],2",
        "{\"\u{e9}\":\"\\u00e9\\n\"}",
        "[\n]",
    ];
    for (index, each) in texts.iter().enumerate() {
        run(&first, insert, params![format!("text-{index}"), *each]).await?;
    }
    let read = "SELECT body FROM host_notes WHERE id LIKE 'text-%' ORDER BY rowid";
    for work in [&second, &host(connect()?)?] {
        let rows = run(work, read, &[]).await?;
        let found = rows
            .iter()
            .map(|row| text(row, 0))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(found, texts);
    }
    Ok(())
}

#[tokio::test]
async fn organizations_live_behind_the_protocol() -> Result<()> {
    let server = Server::new()?;
    contract(|| double(&server)).await
}

#[tokio::test]
#[ignore = "needs TENKACLOUD_SQLD, the path of an sqld"]
async fn organizations_live_on_a_real_server() -> Result<()> {
    let server = Sqld::start().await;
    contract(|| Ok(server.remote())).await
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
