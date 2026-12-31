//! Protocol fixture shared with service-level admission tests.
use std::cell::{Cell, RefCell};

use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_core::db::{SqlDatabase, SqlValue};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_replica::Turso;
use tenkacloud_sqlite::LocalDatabase;

const TOKEN: &str = "fixture-token";

/// Answers as `sqld` does.
pub struct Server {
    database: LocalDatabase,
    /// What the next request gets instead of an answer.
    pub instead: RefCell<Option<Instead>>,
    /// How many requests it has no room for.
    pub crowded: Cell<usize>,
    pub asked: Cell<usize>,
}

pub enum Instead {
    Status(u16),
    Silence,
    Lost,
    Error {
        sql: &'static str,
        code: &'static str,
    },
}

impl Server {
    pub fn new() -> Result<Rc<Self>> {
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

pub fn double(server: &Rc<Server>) -> Result<Turso> {
    let transport = Rc::clone(server) as _;
    Turso::new(transport, "libsql://db.example.test", Some(TOKEN))
}
