//! Batches over HTTP, as Turso and every libSQL server take them ("Hrana over HTTP").

use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tenkacloud_core::db::{Row, SqlValue};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_https::message::{Request, Transport, within};
use url::Url;

use crate::remote::{Remote, RemoteFault, Statement};

/// A batch that did not answer until then is asked about again.
const DEADLINE_MS: u64 = 10_000;
const MAX_ANSWER: usize = 64 * 1024 * 1024;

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

/// `BEGIN`, every statement as long as the one before it succeeded, `COMMIT`, and `ROLLBACK`
/// unless that happened.
fn pipeline(statements: &[Statement]) -> String {
    let writes = statements
        .iter()
        .any(|each| !each.sql.starts_with("SELECT"));
    let begin = if writes { "BEGIN IMMEDIATE" } else { "BEGIN" };
    let after = |step: usize| Some(json!({ "type": "ok", "step": step }));
    let mut steps = vec![step(begin, &[], None)];
    for (index, each) in statements.iter().enumerate() {
        steps.push(step(&each.sql, &each.values, after(index)));
    }
    let commit = steps.len();
    steps.push(step("COMMIT", &[], after(commit - 1)));
    let open = json!({ "type": "not", "cond": after(commit) });
    steps.push(step("ROLLBACK", &[], Some(open)));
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

/// What the batch of `count` statements led to.
fn outcome(answer: &[u8], count: usize) -> Result<Vec<Vec<Row>>, RemoteFault> {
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
        return Err(if own {
            RemoteFault::Refused(reason)
        } else {
            unknown(reason)
        });
    }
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
    let rows = (1..commit).map(rows).collect::<Result<Vec<_>>>();
    // Committed, but unreadable: asking again is the only way to know what holds now.
    rows.map_err(|fault| unknown(fault.to_string()))
}

#[async_trait(?Send)]
impl Remote for Turso {
    async fn batch(&self, statements: Vec<Statement>) -> Result<Vec<Vec<Row>>, RemoteFault> {
        let asked = self.ask(pipeline(&statements)).await;
        let (status, body) =
            asked.map_err(|fault: Fault| RemoteFault::Unknown(fault.to_string()))?;
        let Some(body) = body else {
            return Err(RemoteFault::Refused("The answer is too large.".into()));
        };
        match status {
            200 => outcome(&body, statements.len()),
            // The token or the address is wrong; trying again does not help.
            400..=407 | 409..=428 => Err(RemoteFault::Refused(format!("HTTP {status}"))),
            _ => Err(RemoteFault::Unknown(format!("HTTP {status}"))),
        }
    }
}
