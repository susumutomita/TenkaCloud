//! D1 as a Worker or Cloudflare's API reaches it, against a double with the limits of its
//! documentation.

mod contract;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_core::db::{SqlDatabase, SqlValue};
use tenkacloud_core::error::Result;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_replica::{D1, Door, Remote, RemoteFault, Statement, d1_fault};
use tenkacloud_sqlite::LocalDatabase;

use contract::contract;

const PARAMETERS: usize = 100;
const LONGEST_STATEMENT: usize = 100_000;
const LARGEST_VALUE: usize = 2_000_000;
/// JavaScript, through which every answer goes, knows no larger integers exactly.
const EXACT: i64 = 1 << 53;

struct Database {
    database: LocalDatabase,
    /// What the next batches get instead of an answer.
    instead: RefCell<Vec<Option<&'static str>>>,
    asked: Cell<usize>,
}

impl Database {
    fn new() -> Result<Rc<Self>> {
        let database = LocalDatabase::memory()?;
        database.exec("PRAGMA foreign_keys=ON")?;
        Ok(Rc::new(Self {
            database,
            instead: RefCell::default(),
            asked: Cell::default(),
        }))
    }

    fn execute(&self, statement: &Value) -> Result<Value> {
        let sql = statement["sql"].as_str().expect("sql");
        let params = statement["params"].as_array().expect("params").iter();
        let params = params.map(|text| text.as_str().expect("only text").into());
        let params = params.collect::<Vec<SqlValue>>();
        assert!(params.len() <= PARAMETERS, "{} parameters", params.len());
        assert!(sql.len() <= LONGEST_STATEMENT, "{} bytes", sql.len());
        for value in &params {
            assert!(matches!(value, SqlValue::Text(text) if text.len() <= LARGEST_VALUE));
        }
        let rows = self.database.query(sql, &params)?;
        let value = |value: &SqlValue| match value {
            SqlValue::Null => Value::Null,
            SqlValue::Integer(value) => {
                assert!(value.abs() < EXACT, "{value} is not exact");
                json!(value)
            }
            SqlValue::Text(value) => json!(value),
        };
        let rows = rows
            .iter()
            .map(|row| Value::from_iter(row.iter().map(value)));
        Ok(Value::from_iter(rows))
    }
}

struct Way(Rc<Database>);

#[async_trait(?Send)]
impl Door for Way {
    async fn send(&self, batch: Vec<Value>) -> Result<Vec<Value>, RemoteFault> {
        let database = &self.0;
        database.asked.set(database.asked.get() + 1);
        let instead = database.instead.borrow_mut().pop().flatten();
        match instead {
            Some("silence") => std::future::pending().await,
            Some(message) => return Err(d1_fault(message)),
            None => {}
        }
        database.database.exec("BEGIN").expect("begin");
        let answers = batch.iter().map(|statement| database.execute(statement));
        let answers = answers.collect::<Result<Vec<_>>>();
        let end = if answers.is_ok() {
            "COMMIT"
        } else {
            "ROLLBACK"
        };
        database.database.exec(end).expect("end");
        answers.map_err(|error| d1_fault(&format!("D1_ERROR: {error}: SQLITE_CONSTRAINT")))
    }
}

struct Clock;

#[async_trait(?Send)]
impl Transport for Clock {
    async fn send(&self, _request: Request) -> Result<Response> {
        panic!("only the door leads to the database")
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

fn open(database: &Rc<Database>) -> D1<Way> {
    D1::new(Way(Rc::clone(database)), Rc::new(Clock))
}

#[tokio::test]
async fn organizations_live_in_d1_within_its_limits() -> Result<()> {
    let database = Database::new()?;
    contract(|| Ok(Rc::new(open(&database)))).await
}

/// Only a statement that D1 itself refused is known to have changed nothing. A read is asked again,
/// and what became of a write has to be found out first.
#[tokio::test(start_paused = true)]
async fn only_a_refused_statement_is_final_in_d1() -> Result<()> {
    let database = Database::new()?;
    let remote = open(&database);
    let write = "CREATE TABLE IF NOT EXISTS once(id TEXT) STRICT";
    let refused = "D1_ERROR: NOT NULL constraint failed: a.b: SQLITE_CONSTRAINT";
    let cases = [
        (
            "D1_ERROR: no such table: a: SQLITE_ERROR",
            "SELECT 1",
            1,
            "refused",
        ),
        (refused, write, 1, "refused"),
        ("D1_ERROR: Network connection lost.", "SELECT 1", 2, "read"),
        ("D1_ERROR: D1 DB is overloaded.", "SELECT 1", 2, "read"),
        ("D1_ERROR: Network connection lost.", write, 1, "unknown"),
        ("silence", "SELECT 1", 2, "read"),
        ("silence", write, 1, "unknown"),
    ];
    for (instead, sql, asked, expected) in cases {
        database.instead.replace(vec![Some(instead)]);
        database.asked.set(0);
        let answer = remote.batch(vec![Statement::new(sql, &[])]).await;
        let found = match &answer {
            Ok(_) => "read",
            Err(RemoteFault::Refused(..)) => "refused",
            Err(RemoteFault::Unknown(_)) => "unknown",
        };
        let what = (instead, sql);
        assert_eq!((found, database.asked.get()), (expected, asked), "{what:?}");
    }
    Ok(())
}
