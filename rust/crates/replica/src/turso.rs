//! Batches over HTTP, as Turso and every libSQL server take them ("Hrana over HTTP").

use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tenkacloud_core::db::{Row, SqlValue};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_https::message::{Request, Transport, within};
use url::Url;

use crate::remote::{Answer, Remote, RemoteFault, Statement};

/// A batch that did not answer until then is asked about again.
const DEADLINE_MS: u64 = 10_000;
const MAX_ANSWER: usize = 64 * 1024 * 1024;
/// How long a read waits that the server has no room for at the moment, each time twice as long.
const PAUSES_MS: std::ops::RangeInclusive<u64> = 100..=3_200;

pub struct Turso {
    transport: Rc<dyn Transport>,
    pipeline: Url,
    token: Option<String>,
}

impl Turso {
    /// `address` is `libsql://…` or `https://…`; plain HTTP only reaches this machine.
    pub fn new(transport: Rc<dyn Transport>, address: &str, token: Option<&str>) -> Result<Self> {
        let address = match address.strip_prefix("libsql://") {
            Some(rest) => format!("https://{rest}"),
            None => address.to_owned(),
        };
        let Some(url) = Url::parse(&address).ok().filter(usable) else {
            fail!(
                "The database needs a libsql:// or https:// address without credentials or a path."
            );
        };
        let Ok(pipeline) = url.join("/v2/pipeline") else {
            fail!("The database address is invalid.");
        };
        Ok(Self {
            transport,
            pipeline,
            token: token.map(str::to_owned),
        })
    }

    async fn ask(&self, body: String) -> Result<(u16, Option<Vec<u8>>)> {
        let mut request = Request::post(self.pipeline.clone(), body);
        request = request.header("content-type", "application/json");
        if let Some(token) = &self.token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let exchange = async {
            let answer = self.transport.send(request).await?;
            let status = answer.status;
            Ok((status, answer.read_within(MAX_ANSWER).await?))
        };
        within(&*self.transport, DEADLINE_MS, exchange).await
    }
}

fn usable(url: &Url) -> bool {
    let plain = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    (plain || url.scheme() == "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none()
}

fn encode(value: &SqlValue) -> Value {
    match value {
        SqlValue::Null => json!({ "type": "null" }),
        SqlValue::Integer(value) => json!({ "type": "integer", "value": value.to_string() }),
        SqlValue::Text(value) => json!({ "type": "text", "value": value }),
    }
}

fn decode(value: &mut Value) -> Result<SqlValue> {
    let kind = value["type"].as_str().unwrap_or_default().to_owned();
    match (kind.as_str(), value["value"].take()) {
        ("null", _) => Ok(SqlValue::Null),
        ("text", Value::String(text)) => Ok(SqlValue::Text(text)),
        ("integer", Value::String(digits)) => match digits.parse() {
            Ok(integer) => Ok(SqlValue::Integer(integer)),
            Err(_) => fail!("The database sent an invalid integer."),
        },
        _ => fail!("The database sent a value of another type."),
    }
}

fn step(sql: &str, values: &[SqlValue], condition: Option<Value>) -> Value {
    let values: Vec<Value> = values.iter().map(encode).collect();
    let statement = json!({ "sql": sql, "args": values, "want_rows": true });
    match condition {
        Some(condition) => json!({ "condition": condition, "stmt": statement }),
        None => json!({ "stmt": statement }),
    }
}

fn only_reads(statements: &[Statement]) -> bool {
    statements.iter().all(|each| each.sql.starts_with("SELECT"))
}

/// `BEGIN`, every statement as long as the one before it succeeded, `COMMIT`, and `ROLLBACK`
/// unless that happened. All of it only if the step `cause` succeeded.
fn transaction(steps: &mut Vec<Value>, statements: &[Statement], cause: Option<usize>) {
    let begin = if only_reads(statements) {
        "BEGIN"
    } else {
        "BEGIN IMMEDIATE"
    };
    let after = |step: usize| json!({ "type": "ok", "step": step });
    steps.push(step(begin, &[], cause.map(after)));
    for each in statements {
        let before = steps.len() - 1;
        steps.push(step(&each.sql, &each.values, Some(after(before))));
    }
    let commit = steps.len();
    steps.push(step("COMMIT", &[], Some(after(commit - 1))));
    let mut open = json!({ "type": "not", "cond": after(commit) });
    if let Some(cause) = cause {
        open = json!({ "type": "and", "conds": [after(cause), open] });
    }
    steps.push(step("ROLLBACK", &[], Some(open)));
}

/// `otherwise` runs after the `ROLLBACK` of `statements`, if there was one.
fn pipeline(statements: &[Statement], otherwise: &[Statement]) -> String {
    let mut steps = Vec::new();
    transaction(&mut steps, statements, None);
    if !otherwise.is_empty() {
        let rollback = steps.len() - 1;
        transaction(&mut steps, otherwise, Some(rollback));
    }
    json!({
        "baton": null,
        "requests": [{ "type": "batch", "batch": { "steps": steps } }, { "type": "close" }],
    })
    .to_string()
}

fn reason(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("no reason given");
    match error["code"].as_str() {
        Some(code) => format!("{code}: {message}"),
        None => message.to_owned(),
    }
}

/// The rows of the `count` statements between the steps `begin` and `COMMIT`.
fn rows(batch: &mut Value, begin: usize, count: usize) -> Result<Answer> {
    let rows = |step: usize| {
        let Value::Array(rows) = batch["step_results"][step]["rows"].take() else {
            fail!("The database sent no rows.");
        };
        rows.into_iter()
            .map(|row| match row {
                Value::Array(mut values) => values.iter_mut().map(decode).collect(),
                _ => fail!("The database sent an invalid row."),
            })
            .collect::<Result<Vec<Row>>>()
    };
    (begin + 1..=begin + count).map(rows).collect()
}

/// What the batch of `count` statements led to, or the `otherwise` ones after it.
fn outcome(answer: &[u8], count: usize, otherwise: usize) -> Result<Answer, RemoteFault> {
    let unknown = |reason: String| RemoteFault::Unknown(reason);
    let mut answer: Value =
        serde_json::from_slice(answer).map_err(|error| unknown(error.to_string()))?;
    let batch = &mut answer["results"][0];
    if batch["type"] != "ok" {
        return Err(unknown(reason(&batch["error"])));
    }
    let mut batch = batch["response"]["result"].take();
    let commit = count + 1;
    if batch["step_results"][commit].is_null() {
        let failed = (0..=commit).find(|step| !batch["step_errors"][*step].is_null());
        let Some(failed) = failed else {
            return Err(unknown("The batch ended without a reason.".into()));
        };
        let error = &batch["step_errors"][failed];
        let busy = error["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("SQLITE_BUSY"));
        // Whoever cannot begin or commit now may be able to later.
        let own = (1..commit).contains(&failed) && !busy;
        let reason = reason(error);
        if !own {
            return Err(unknown(reason));
        }
        // Without them the caller asks once more, and hears then what is wrong.
        let instead = rows(&mut batch, commit + 2, otherwise).unwrap_or_default();
        return Err(RemoteFault::Refused(reason, instead));
    }
    // Committed, but unreadable: asking again is the only way to know what holds now.
    rows(&mut batch, 0, count).map_err(|fault| unknown(fault.to_string()))
}

#[async_trait(?Send)]
impl Remote for Turso {
    async fn batch_or(
        &self,
        statements: Vec<Statement>,
        otherwise: Vec<Statement>,
    ) -> Result<Answer, RemoteFault> {
        let refused = |reason: String| Err(RemoteFault::Refused(reason, Answer::new()));
        let mut pause = *PAUSES_MS.start();
        loop {
            let asked = self.ask(pipeline(&statements, &otherwise)).await;
            let (status, body) =
                asked.map_err(|fault: Fault| RemoteFault::Unknown(fault.to_string()))?;
            let Some(body) = body else {
                return refused("The answer is too large.".into());
            };
            let answered = match status {
                200 => outcome(&body, statements.len(), otherwise.len()),
                // The token or the address is wrong; trying again does not help.
                400..=407 | 409..=428 => return refused(format!("HTTP {status}")),
                _ => return Err(RemoteFault::Unknown(format!("HTTP {status}"))),
            };
            // It answers so when others lock it, or when it sends too much to all of them at once.
            // Whoever writes has to find out first what became of that.
            let later = matches!(answered, Err(RemoteFault::Unknown(_)))
                && only_reads(&statements)
                && PAUSES_MS.contains(&pause);
            if !later {
                return answered;
            }
            self.transport.elapsed(pause).await;
            pause *= 2;
        }
    }
}
