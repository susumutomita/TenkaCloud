//! Batches on D1, Cloudflare's own database, whichever way they get there.

use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tenkacloud_core::db::{Row, SqlValue};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_https::message::{Transport, within};

use crate::remote::{Answer, DEADLINE_MS, Remote, RemoteFault, Statement, only_reads, patiently};

/// D1 keeps no row of more than 2,000,000 bytes. This leaves room for the rest of the row.
const LARGEST: usize = 1_990_000;
/// How D1 ends a message about a batch that can never succeed. It undid the batch then.
const REFUSALS: [&str; 5] = [
    "SQLITE_CONSTRAINT",
    "SQLITE_ERROR",
    "SQLITE_MISMATCH",
    "SQLITE_RANGE",
    "SQLITE_TOOBIG",
];

/// A way to a D1 database: the binding of a Worker, or Cloudflare's API.
#[async_trait(?Send)]
pub trait Door {
    /// Has D1 run `batch` in one transaction. Each statement of it is `{"sql":…,"params":[…]}` with
    /// parameters that are text. The answer has an array for each, of the rows that it led to, and
    /// each row is the array of its columns.
    async fn send(&self, batch: Vec<Value>) -> Result<Vec<Value>, RemoteFault>;
}

pub struct D1<D> {
    door: D,
    /// Its clock.
    transport: Rc<dyn Transport>,
}

impl<D: Door> D1<D> {
    pub fn new(door: D, transport: Rc<dyn Transport>) -> Self {
        Self { door, transport }
    }

    async fn ask(&self, statements: &[Statement]) -> Result<Answer, RemoteFault> {
        let batch = statements.iter().map(written).collect::<Result<_>>();
        let batch =
            batch.map_err(|fault| RemoteFault::Refused(fault.to_string(), Answer::new()))?;
        let exchange = async { Ok(self.door.send(batch).await) };
        let unknown = |fault: Fault| RemoteFault::Unknown(fault.to_string());
        let answer = within(&*self.transport, DEADLINE_MS, exchange).await;
        let answer = answer.map_err(unknown)??;
        if answer.len() != statements.len() {
            return Err(RemoteFault::Unknown(
                "D1 did not answer to every statement.".into(),
            ));
        }
        let answer = answer.into_iter().map(rows).collect::<Result<_>>();
        answer.map_err(unknown)
    }
}

/// What it means that D1 answered with `message` instead of rows.
pub fn d1_fault(message: &str) -> RemoteFault {
    if REFUSALS.iter().any(|code| message.contains(code)) {
        RemoteFault::Refused(message.to_owned(), Answer::new())
    } else {
        RemoteFault::Unknown(message.to_owned())
    }
}

/// The statement as D1 takes it. Its API only takes text as parameters, and a number of
/// JavaScript, which is what a Worker would give it, is not exact. So whatever is no text stands
/// in the statement itself.
fn written(statement: &Statement) -> Result<Value> {
    let mut sql = String::with_capacity(statement.sql.len() + 64);
    let mut params = Vec::new();
    let (mut rest, mut quoted, mut next) = (&*statement.sql, false, 0);
    while let Some(at) = rest.find(['?', '\'']) {
        sql.push_str(&rest[..at]);
        let mark = &rest[at..=at];
        rest = &rest[at + 1..];
        if mark == "'" {
            quoted = !quoted;
        }
        if mark == "'" || quoted {
            sql.push_str(mark);
            continue;
        }
        let digits = rest.find(|each: char| !each.is_ascii_digit());
        let (number, after) = rest.split_at(digits.unwrap_or(rest.len()));
        rest = after;
        let index = match number.parse::<usize>() {
            Ok(number) => number.wrapping_sub(1),
            Err(_) => next,
        };
        next = next.max(index.wrapping_add(1));
        match statement.values.get(index) {
            Some(SqlValue::Text(text)) => {
                sql.push('?');
                params.push(text);
            }
            // Two minus signs in a row would begin a comment.
            Some(SqlValue::Integer(value)) => sql.push_str(&format!("({value})")),
            Some(SqlValue::Null) => sql.push_str("NULL"),
            None => fail!("A statement has more places than values."),
        }
    }
    sql.push_str(rest);
    Ok(json!({ "sql": sql, "params": params }))
}

fn rows(answer: Value) -> Result<Vec<Row>> {
    let Value::Array(rows) = answer else {
        fail!("The database sent no rows.");
    };
    let row = |row| match row {
        Value::Array(values) => values.into_iter().map(value).collect(),
        _ => fail!("The database sent an invalid row."),
    };
    rows.into_iter().map(row).collect()
}

fn value(value: Value) -> Result<SqlValue> {
    match value {
        Value::Null => Ok(SqlValue::Null),
        Value::String(text) => Ok(SqlValue::Text(text)),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => Ok(SqlValue::Integer(integer)),
            None => fail!("The database sent an invalid integer."),
        },
        _ => fail!("The database sent a value of another type."),
    }
}

#[async_trait(?Send)]
impl<D: Door> Remote for D1<D> {
    fn largest(&self) -> usize {
        LARGEST
    }

    async fn batch_or(
        &self,
        statements: Vec<Statement>,
        otherwise: Vec<Statement>,
    ) -> Result<Answer, RemoteFault> {
        let ask = async || Ok(self.ask(&statements).await);
        let answered = patiently(&*self.transport, only_reads(&statements), ask).await;
        match answered {
            // A batch of D1 cannot go on after it was undone, so this takes a second one.
            // Without an answer to that, whoever needs to know asks again.
            Err(RemoteFault::Refused(reason, _)) if !otherwise.is_empty() => {
                let instead = self.ask(&otherwise).await.unwrap_or_default();
                Err(RemoteFault::Refused(reason, instead))
            }
            answered => answered,
        }
    }
}
