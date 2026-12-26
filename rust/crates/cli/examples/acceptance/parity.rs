//! The rules decide the same in the executable and inside a Worker: one script of requests, with
//! the same time and the same chance, gives the same answers and leaves the same rows behind.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use serde_json::{Value, json};
use tenkacloud_battle::BundleLoader;
use tenkacloud_cloud::PublicProbe;
use tenkacloud_core::db::SqlValue;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::Head;
use tenkacloud_core::platform::Platform;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::Transport;
use tenkacloud_replica::{Remote, Statement, Turso, create_organization};
use tenkacloud_worker::{Body, Catalog, Machine, Service};

use crate::event::{field, send};
use crate::io;

const ORGANIZATION: &str = "acme";
const ADMIN: &str = "https://admin.example";
const PORTAL: &str = "https://play.example";
/// 2026-12-01T00:00:00Z.
const START: i64 = 1_796_083_200_000;
const MOVES: usize = 120;

/// What both services are set up with.
pub fn deployments() -> [Value; 2] {
    let key = "parity".repeat(8);
    [
        json!({ "role": "admin", "origin": ADMIN, "participantOrigin": PORTAL, "masterKey": key }),
        json!({ "role": "participant", "origin": PORTAL, "masterKey": key }),
    ]
}

/// The script's time and chance, as in `parity.js`.
#[derive(Default)]
struct Scripted {
    now: Cell<i64>,
    drawn: Cell<u32>,
    log: RefCell<Vec<String>>,
}

impl Platform for Scripted {
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        for byte in out {
            let drawn = self.drawn.get().wrapping_mul(1_664_525);
            self.drawn.set(drawn.wrapping_add(1_013_904_223));
            *byte = self.drawn.get().to_be_bytes()[0];
        }
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {
        self.log("A task without an organization was dropped.");
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        if milliseconds < 1_000 {
            return LocalPlatform.sleep(milliseconds);
        }
        Box::pin(std::future::pending())
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

/// The rules in this process.
struct Native {
    script: Rc<Scripted>,
    services: [Service; 2],
}

impl Native {
    fn new(database: &str, catalog: &str) -> Result<Self> {
        let script = Rc::new(Scripted::default());
        let service = |deployment: Value| {
            let transport: Rc<dyn Transport> = Rc::new(DirectTransport::new());
            let machine = Machine {
                remote: Rc::new(Turso::new(Rc::clone(&transport), database, None)?),
                platform: Rc::clone(&script) as _,
                transport,
            };
            let catalog: Catalog = serde_json::from_str(catalog)?;
            let plugins = Rc::new(BundleLoader::new());
            let deployment = serde_json::from_value(deployment)?;
            Service::new(
                machine,
                plugins,
                Box::new(|| Rc::new(PublicProbe::default()) as _),
                deployment,
                catalog,
            )
        };
        let [admin, participant] = deployments();
        Ok(Self {
            services: [service(admin)?, service(participant)?],
            script,
        })
    }

    async fn perform(&self, call: &Value) -> Result<Value> {
        self.script
            .now
            .set(call["now"].as_i64().unwrap_or_default());
        self.script.log.take();
        let service = &self.services[usize::from(call["role"] == "participant")];
        if let Some(organization) = call["organization"].as_str() {
            let until = call["until"].as_i64().unwrap_or_default();
            service.attend(organization, until).await?;
            return Ok(json!({ "log": self.script.log.take() }));
        }
        let mut headers = HeaderMap::new();
        for (name, value) in call["headers"].as_object().into_iter().flatten() {
            let value = HeaderValue::from_str(value.as_str().unwrap_or_default());
            let name = HeaderName::from_bytes(name.as_bytes());
            headers.insert(name.map_err(io)?, value.map_err(io)?);
        }
        let head = Head {
            method: Method::from_bytes(field(call, "/method")?.as_bytes()).map_err(io)?,
            target: field(call, "/target")?,
            headers,
        };
        let remote = field(call, "/headers/cf-connecting-ip")?;
        let body = call["body"].as_str().unwrap_or_default().to_owned();
        let reply = service.answer(&head, &remote, async |_| Ok(body)).await;
        let headers = reply.headers.iter();
        let headers = headers.flat_map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            [name.as_str().to_owned(), value]
        });
        let mut answer = json!({
            "status": reply.status, "headers": headers.collect::<Vec<_>>(),
            "guessed": reply.guessed, "log": self.script.log.take(),
        });
        match reply.body {
            Body::Text(text) => answer["text"] = text.into(),
            Body::File(file) => answer["file"] = file.into(),
        }
        if let Some(waiting) = reply.waiting {
            answer["waiting"] = waiting.into();
        }
        Ok(answer)
    }
}

enum Side {
    Native(Box<Native>),
    Worker(String),
}

impl Side {
    async fn perform(&self, call: Value) -> Result<Value> {
        match self {
            Self::Native(native) => native.perform(&call).await,
            Self::Worker(origin) => send(origin, "", "POST", "/", call).await,
        }
    }
}

/// One side playing the script, and everything it was told.
struct Play {
    side: Side,
    now: i64,
    told: Vec<(String, Value)>,
}

impl Play {
    async fn ask(&mut self, token: &str, method: &str, target: &str, body: Value) -> Result<Value> {
        let portal = target.starts_with("/api/portal");
        let origin = if portal { PORTAL } else { ADMIN };
        let mut headers = json!({
            "host": origin.trim_start_matches("https://"), "content-type": "application/json",
            "cf-connecting-ip": "192.0.2.1",
        });
        if !token.is_empty() {
            headers["authorization"] = format!("Bearer {token}").into();
        }
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let call = json!({
            "role": if portal { "participant" } else { "admin" }, "now": self.now,
            "method": method, "target": target, "headers": headers, "body": body,
        });
        let answer = self.side.perform(call).await?;
        let text = answer["text"].as_str().unwrap_or("null");
        let told = serde_json::from_str(text).unwrap_or(Value::Null);
        self.told.push((format!("{method} {target}"), answer));
        Ok(told)
    }

    async fn look(&mut self) -> Result<()> {
        let call = json!({
            "role": "admin", "now": self.now, "organization": ORGANIZATION, "until": self.now + 1,
        });
        let looked = self.side.perform(call).await?;
        self.told.push(("look".to_owned(), looked));
        Ok(())
    }

    async fn everything(&mut self, organizer: &str, event: &str, teams: &[String]) -> Result<()> {
        for target in ["/api/events", event, "/api/host/catalog"] {
            self.ask(organizer, "GET", target, Value::Null).await?;
        }
        let keys = format!("{event}?withTeamLoginKeys=true");
        self.ask(organizer, "GET", &keys, Value::Null).await?;
        for team in teams {
            for part in [
                "me",
                "me/score-events",
                "me/notifications",
                "me/coordination/projection",
                "leaderboard",
                "leaderboard/score-events",
            ] {
                let target = format!("/api/portal/{part}");
                self.ask(team, "GET", &target, Value::Null).await?;
            }
        }
        Ok(())
    }

    /// A whole competition with good and bad moves, up to its end and its removal.
    async fn compete(&mut self, key: &str, problem: &str) -> Result<()> {
        self.ask("", "GET", "/runtime-config.json", Value::Null)
            .await?;
        self.ask("", "GET", "/", Value::Null).await?;
        self.ask(key, "GET", "/api/events", Value::Null).await?;
        let login = json!({ "key": key });
        let session = self.ask("", "POST", "/api/host/login", login).await?;
        let organizer = &field(&session, "/idToken")?;
        let wrong = json!({ "name": "", "teams": [], "problems": [] });
        self.ask(organizer, "POST", "/api/events", wrong).await?;
        let event = json!({
            "name": "決勝 – Final", "problems": [{ "problemId": problem }],
            "teams": [{ "internalSlug": "alpha" }, { "internalSlug": "beta" }],
        });
        let created = self.ask(organizer, "POST", "/api/events", event).await?;
        let event = &format!("/api/events/{}", field(&created, "/eventId")?);
        let mut teams = Vec::new();
        for index in 0..2 {
            let login = field(&created, &format!("/teams/{index}/teamLoginKey"))?;
            let target = "/api/portal/session";
            let session = self.ask(&login, "POST", target, Value::Null).await?;
            teams.push(field(&session, "/token")?);
        }
        self.ask(organizer, "POST", &format!("{event}/deploy"), json!({}))
            .await?;
        self.look().await?;
        let schedule = json!({
            "startNow": true, "durationMinutes": 60, "scoreboardFreezeMinutes": 10,
        });
        self.ask(organizer, "PATCH", &format!("{event}/schedule"), schedule)
            .await?;
        self.everything(organizer, event, &teams).await?;
        let notice = json!({ "message": "始めてください" });
        let target = format!("{event}/notifications");
        self.ask(organizer, "POST", &target, notice).await?;
        let renamed = json!({ "teamName": "チーム α" });
        self.ask(&teams[0], "PATCH", "/api/portal/me", renamed)
            .await?;
        let operate = "/api/portal/me/coordination/op";
        for team in &teams {
            let ready = json!({ "op": { "kind": "ready" } });
            self.ask(team, "POST", operate, ready).await?;
        }
        for index in 0..MOVES {
            // Quick at first; the end comes after the scoreboard froze.
            self.now += if index % 10 == 9 { 200_000 } else { 1_700 };
            let team = &teams[index % 2];
            let target = "/api/portal/me/coordination/projection";
            let view = self.ask(team, "GET", target, Value::Null).await?;
            let orders = view
                .pointer("/projection/myContracts")
                .and_then(Value::as_array);
            let orders = orders.map(Vec::as_slice).unwrap_or_default();
            let allows = |order: &&Value| {
                let methods = order["allowedMethods"].as_array();
                let leaks = methods.is_some_and(|methods| methods.contains(&json!("leak")));
                leaks && order["status"] == "open"
            };
            // Mostly a good move, else whatever the order asks for, without an answer to it.
            let good = orders.iter().find(allows).filter(|_| index % 5 != 4);
            let Some(order) = good.or(orders.get(index * 7 % orders.len().max(1))) else {
                continue;
            };
            let kind = match good {
                Some(_) => json!("leak"),
                None => order["allowedMethods"][0].clone(),
            };
            let op = json!({ "kind": kind, "contractId": order["id"] });
            self.ask(team, "POST", operate, json!({ "op": op })).await?;
        }
        self.everything(organizer, event, &teams).await?;
        self.now += 3_600_000;
        self.look().await?;
        self.everything(organizer, event, &teams).await?;
        self.ask(organizer, "DELETE", event, Value::Null).await?;
        self.look().await?;
        let archive = format!("{event}/archive");
        self.ask(organizer, "POST", &archive, Value::Null).await?;
        self.everything(organizer, event, &teams).await?;
        Ok(())
    }
}

/// Everything stored, but for what the database's own clock wrote, and for the order in which work
/// that ended together was stored.
async fn rows(database: &str) -> Result<Vec<Vec<SqlValue>>> {
    let remote = Turso::new(Rc::new(DirectTransport::new()), database, None)?;
    let rows = "SELECT name,id,body FROM tenkacloud_rows ORDER BY name,id";
    let organizations = "SELECT id,generation FROM tenkacloud_organizations";
    let statements = [rows, organizations].map(|sql| Statement::new(sql, &[]));
    let answers = remote.batch(statements.into()).await?;
    Ok(answers.into_iter().flatten().collect())
}

/// Fails with what surrounds the first difference.
fn alike<T: PartialEq + std::fmt::Debug>(what: &str, native: &[T], worker: &[T]) -> Result<()> {
    if native.len() != worker.len() {
        fail!("{} and {} {what}s", native.len(), worker.len());
    }
    let mut differing = native.iter().zip(worker).enumerate();
    if let Some((index, (native, worker))) =
        differing.find(|(_, (native, worker))| native != worker)
    {
        let texts = [format!("{native:?}"), format!("{worker:?}")];
        let [native, worker] = texts
            .each_ref()
            .map(|text| text.chars().collect::<Vec<_>>());
        let same = native
            .iter()
            .zip(&worker)
            .take_while(|(a, b)| a == b)
            .count();
        let part = |text: &[char]| -> String {
            text.iter()
                .skip(same.saturating_sub(200))
                .take(500)
                .collect()
        };
        let (native, worker) = (part(&native), part(&worker));
        fail!("The {what} {index} differs:\nnative: {native}\nworker: {worker}");
    }
    Ok(())
}

/// Plays the script on both databases; the Worker at `origin` uses the second one.
pub async fn compare(databases: [&str; 2], origin: &str, catalog: &str) -> Result<()> {
    let problem = serde_json::from_str::<Catalog>(catalog)?;
    let Some(problem) = problem
        .battles
        .first()
        .map(|battle| battle.problem_id.clone())
    else {
        fail!("The catalog has no Battle to play.");
    };
    let mut plays = Vec::new();
    for (index, database) in databases.into_iter().enumerate() {
        let remote = Turso::new(Rc::new(DirectTransport::new()), database, None)?;
        create_organization(&remote, ORGANIZATION).await?;
        // The operator's command is native on both sides.
        let operator = Native::new(database, catalog)?;
        operator.script.now.set(START);
        let organization = operator.services[0].organization(ORGANIZATION).await?;
        let key = organization
            .run(async |host| host.rotate_organizer_key())
            .await?;
        let mut play = Play {
            side: match index {
                0 => Side::Native(Box::new(Native::new(database, catalog)?)),
                _ => Side::Worker(origin.to_owned()),
            },
            now: START,
            told: Vec::new(),
        };
        play.compete(&key, &problem).await?;
        plays.push((play.told, rows(database).await?));
    }
    let [(native, native_rows), (worker, worker_rows)] = &plays[..] else {
        fail!("Two sides play.");
    };
    alike("answer", native, worker)?;
    alike("row", native_rows, worker_rows)?;
    let refused = native
        .iter()
        .filter(|(_, answer)| answer["status"].as_u64() >= Some(400));
    println!(
        "  {} requests, {} of them refused, and {} rows are the same in both",
        native.len(),
        refused.count(),
        native_rows.len()
    );
    Ok(())
}
