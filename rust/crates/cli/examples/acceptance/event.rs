//! What an organizer and two teams do over HTTP, on whatever serves the rules.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tenkacloud_cloud::{Credentials, sign};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::iso;
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_https::message::{Request, Response, Transport as _};
use url::Url;

use crate::{PATIENCE, io};

pub const BATTLE: &str = "crypto-battle";
const HELLO: &str = "hello-world";
/// Its stack serves a web page, which the host relays from the Simulator.
pub const PAGE: &str = "kintone-aruaru";
/// Its stack has a function with more rights than the team.
pub const VIEWER: &str = "lambda-settings-viewer";
pub const DOCKER: &str = "sqli-demo";
/// The ID that the host makes from the name of the application's directory.
pub const APPLICATION: &str = "order-desk";
/// What that application deploys to the Simulator that it starts.
pub const STACK: &str = "order-desk-main";
/// The only account of the Simulator.
const SIMULATED: &str = "000000000000";

/// Where a competition is held, with the organizer signed in.
pub struct Site {
    pub admin: String,
    pub participant: String,
    pub organizer: String,
    /// The registered AWS account that a team gets.
    pub account: String,
}

impl Site {
    pub async fn enter(admin: String, participant: String, key: &str) -> Result<Self> {
        let login = json!({ "key": key });
        let session = send(&admin, "", "POST", "/api/host/login", login).await?;
        Ok(Self {
            organizer: field(&session, "/idToken")?,
            admin,
            participant,
            account: SIMULATED.to_owned(),
        })
    }

    pub async fn organize(&self, method: &'static str, path: &str, body: Value) -> Result<Value> {
        send(&self.admin, &self.organizer, method, path, body).await
    }

    /// The ID and the status of each event that the organizer sees.
    pub async fn events(&self) -> Result<Vec<(String, String)>> {
        let answer = self.organize("GET", "/api/events", Value::Null).await?;
        let Some(events) = answer["items"].as_array() else {
            fail!("The organizer lists {answer}");
        };
        let pair = |event| Ok((field(event, "/eventId")?, field(event, "/status")?));
        events.iter().map(pair).collect()
    }
}

/// A key that opens nothing on this service.
pub async fn refused(admin: &str, key: &str) -> Result<()> {
    let login = json!({ "key": key });
    let (status, _) = exchange(admin, "", "POST", "/api/host/login", login).await?;
    let what = "a foreign key is refused with";
    expect(what, &json!(status), &json!(401))
}

/// Another organization of the same service neither sees `event` nor removes it.
pub async fn hidden(event: &Event, neighbor: &Site) -> Result<()> {
    let (admin, organizer) = (&neighbor.admin, &neighbor.organizer);
    for (method, what) in [
        ("GET", "the neighbor's organizer sees"),
        ("DELETE", "the neighbor's organizer removes it with"),
    ] {
        let (status, _) = exchange(admin, organizer, method, &event.path, Value::Null).await?;
        expect(what, &json!(status), &json!(404))?;
    }
    let listed = neighbor.events().await?;
    if listed.iter().any(|(id, _)| event.path.ends_with(id)) {
        fail!("The neighbor lists {}.", event.path);
    }
    Ok(())
}

/// The JSON answer to one request; `null` as `body` sends none.
pub async fn exchange(
    origin: &str,
    token: &str,
    method: &'static str,
    path: &str,
    body: Value,
) -> Result<(u16, Value)> {
    let url = Url::parse(origin)
        .and_then(|origin| origin.join(path))
        .map_err(io)?;
    let mut request = Request::post(
        url,
        if body.is_null() {
            String::new()
        } else {
            body.to_string()
        },
    );
    request.method = method;
    let mut request = request.header("content-type", "application/json");
    if !token.is_empty() {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    receive(request).await
}

pub async fn receive(request: Request) -> Result<(u16, Value)> {
    let response = if request.url.scheme() == "https" {
        ProxiedTransport.send(request).await?
    } else {
        let address = request.url.socket_addrs(|| None).map_err(io)?;
        let Some(address) = address.first() else {
            fail!("{} has no address.", request.url)
        };
        DirectTransport::new().send_to(*address, request).await?
    };
    let status = response.status;
    let body = response.read(8 << 20).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

pub async fn send(
    origin: &str,
    token: &str,
    method: &'static str,
    path: &str,
    body: Value,
) -> Result<Value> {
    let (status, answer) = exchange(origin, token, method, path, body).await?;
    if status >= 300 {
        fail!("{method} {path} answered {status}: {answer}");
    }
    Ok(answer)
}

pub fn field(value: &Value, pointer: &str) -> Result<String> {
    match value.pointer(pointer).and_then(Value::as_str) {
        Some(text) => Ok(text.to_owned()),
        None => fail!("{pointer} is missing in {value}"),
    }
}

pub fn expect(what: &str, actual: &Value, expected: &Value) -> Result<()> {
    if actual != expected {
        fail!("{what}: expected {expected}, got {actual}");
    }
    println!("  {what}: {actual}");
    Ok(())
}

/// An event with one problem and the teams `alpha` and `beta`.
pub struct Event {
    pub problem: &'static str,
    pub path: String,
    teams: [String; 2],
}

impl Event {
    async fn draft(host: &Site, problem: &'static str) -> Result<Self> {
        println!("{problem}");
        let account = if matches!(problem, HELLO | PAGE | VIEWER) {
            json!(host.account)
        } else {
            Value::Null
        };
        let mut teams = [
            json!({ "internalSlug": "alpha" }),
            json!({ "internalSlug": "beta" }),
        ];
        if !account.is_null() {
            // There is one account, so one team uses it.
            teams[0]["awsAccountId"] = account;
        }
        let teams = if matches!(problem, HELLO | PAGE | VIEWER | APPLICATION) {
            &teams[..1]
        } else {
            &teams[..]
        };
        let request =
            json!({ "name": problem, "teams": teams, "problems": [{ "problemId": problem }] });
        let event = host.organize("POST", "/api/events", request).await?;
        let path = format!("/api/events/{}", field(&event, "/eventId")?);
        let mut keys = [String::new(), String::new()];
        for (index, key) in keys.iter_mut().enumerate().take(teams.len()) {
            let login = field(&event, &format!("/teams/{index}/teamLoginKey"))?;
            let play = &host.participant;
            let session = send(play, &login, "POST", "/api/portal/session", Value::Null).await?;
            *key = field(&session, "/token")?;
        }
        Ok(Self {
            problem,
            path,
            teams: keys,
        })
    }

    async fn create(host: &Site, problem: &'static str) -> Result<Self> {
        let event = Self::draft(host, problem).await?;
        host.organize("POST", &format!("{}/deploy", event.path), json!({}))
            .await?;
        if problem == DOCKER {
            // Participants start their own containers.
        } else {
            event.wait(host, "READY", "COMPLETE").await?;
        }
        let schedule = format!("{}/schedule", event.path);
        host.organize("PATCH", &schedule, json!({ "startNow": true }))
            .await?;
        Ok(event)
    }

    /// The event's status, and its environments.
    async fn state(&self, host: &Site) -> Result<(Value, Vec<Value>)> {
        let mut event = host.organize("GET", &self.path, Value::Null).await?;
        let jobs = &event["deploymentsByProblem"][self.problem];
        let jobs = jobs.as_array().cloned().unwrap_or_default();
        Ok((event["status"].take(), jobs))
    }

    /// Until the event has the status `event`, and all of its environments the status `status`.
    pub async fn wait(&self, host: &Site, event: &str, status: &str) -> Result<()> {
        let began = Instant::now();
        loop {
            let (current, jobs) = self.state(host).await?;
            if current == event
                && !jobs.is_empty()
                && jobs.iter().all(|job| job["status"] == status)
            {
                println!("  {status} after {:.1} s", began.elapsed().as_secs_f64());
                return Ok(());
            }
            if began.elapsed() > PATIENCE || jobs.iter().any(|job| job["status"] == "FAILED") {
                fail!("{} is {current} without {status}: {jobs:?}", self.problem);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn play(&self, host: &Site, team: usize, path: &str, body: Value) -> Result<Value> {
        let method = if body.is_null() { "GET" } else { "POST" };
        let path = format!("/api/portal{path}");
        send(&host.participant, &self.teams[team], method, &path, body).await
    }

    pub async fn problem(&self, host: &Site, team: usize) -> Result<Value> {
        let mut me = self.play(host, team, "/me", Value::Null).await?;
        let mut problems = me["problems"].as_array_mut().into_iter().flatten();
        match problems.find(|problem| problem["problemId"] == self.problem) {
            Some(problem) => Ok(problem.take()),
            None => fail!("{} is not shown to its team.", self.problem),
        }
    }

    async fn submit(&self, host: &Site, team: usize, flag: &str) -> Result<Value> {
        let body = json!({ "problemId": self.problem, "flag": flag });
        self.play(host, team, "/me/submit-flag", body).await
    }

    pub async fn tear_down(&self, host: &Site) -> Result<()> {
        host.organize("DELETE", &self.path, Value::Null).await?;
        self.wait(host, "TEARDOWN", "DELETED").await
    }
}

pub async fn battle(host: &Site) -> Result<Event> {
    let event = Event::create(host, BATTLE).await?;
    duel(host, &event).await?;
    Ok(event)
}

/// The organizer starts the match over, and the teams play the new one.
pub async fn rematch(host: &Site, event: &Event) -> Result<()> {
    let path = format!("{}/problems/{BATTLE}/coordination/reset", event.path);
    let started = host.organize("POST", &path, json!({})).await?;
    let (run, ended) = (&started["runId"], &started["previousRunId"]);
    expect("the match that ended was", ended, &json!("default"))?;
    let shown = event.problem(host, 0).await?;
    let shown = json!([shown["coordinationRunId"], shown["score"]]);
    expect("the new match begins with", &shown, &json!([run, 0]))?;
    let old = json!({ "runId": ended, "op": { "kind": "ready" } });
    let path = "/api/portal/me/coordination/op";
    let (status, answer) = exchange(&host.participant, &event.teams[0], "POST", path, old).await?;
    expect(
        "a move of the ended match is refused with",
        &json!([status, answer["error"]]),
        &json!([409, "coordination_run_changed"]),
    )?;
    duel(host, event).await
}

async fn duel(host: &Site, event: &Event) -> Result<()> {
    let ready = json!({ "op": { "kind": "ready" } });
    for team in 0..2 {
        event
            .play(host, team, "/me/coordination/op", ready.clone())
            .await?;
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let view = event
        .play(host, 0, "/me/coordination/projection", Value::Null)
        .await?;
    let orders = view
        .pointer("/projection/myContracts")
        .and_then(Value::as_array);
    let leak = orders.into_iter().flatten().find(|order| {
        let methods = order["allowedMethods"].as_array();
        methods.is_some_and(|methods| methods.iter().any(|method| method == "leak"))
    });
    let Some(order) = leak else {
        fail!("No order can be leaked: {view}")
    };
    let leak = json!({ "op": { "kind": "leak", "contractId": order["id"] } });
    event
        .play(host, 0, "/me/coordination/op", leak.clone())
        .await?;
    let path = "/api/portal/me/coordination/op";
    let (status, _) = exchange(&host.participant, &event.teams[0], "POST", path, leak).await?;
    expect(
        "a repeated move is refused with",
        &json!(status),
        &json!(422),
    )?;
    let scores = [event.problem(host, 0).await?, event.problem(host, 1).await?];
    let scores = json!([scores[0]["score"], scores[1]["score"]]);
    expect("scores", &scores, &json!([10, 0]))
}

/// An event that nobody deploys, starts, ends or removes: all of that was scheduled. The service
/// looks at its schedule once in each `every`.
pub async fn unattended(host: &Site, every: Duration) -> Result<()> {
    let event = Event::draft(host, BATTLE).await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io)?;
    let now = i64::try_from(now.as_millis()).map_err(io)?;
    let after = |seconds: i64| iso(now + seconds * 1000);
    let start = i64::try_from(every.as_secs()).map_err(io)? * 2;
    let times = json!({
        "deployAt": after(1), "startsAt": after(start), "endsAt": after(start + 10),
        "teardownAt": after(start + 10), "timeZone": "Asia/Tokyo",
    });
    let schedule = format!("{}/schedule", event.path);
    host.organize("PATCH", &schedule, times).await?;
    event.wait(host, "READY", "COMPLETE").await?;
    let mut gates = Vec::new();
    let began = Instant::now();
    while gates.last() != Some(&json!("scoring_ended")) {
        let me = event.play(host, 0, "/me", Value::Null).await?;
        let gate = &me["eventGate"]["kind"];
        if gates.last() != Some(gate) {
            gates.push(gate.clone());
        }
        if began.elapsed() > PATIENCE {
            fail!("The schedule was not kept: {gates:?}");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let passed = json!(["scoring_not_started", "ok", "scoring_ended"]);
    expect("the event passes through", &json!(gates), &passed)?;
    event.wait(host, "TEARDOWN", "DELETED").await
}

/// Somebody without a key or an organizer plays alone, until the seats are taken.
pub async fn practice(participant: &str, seats: usize) -> Result<()> {
    println!("practice");
    let take = "/api/portal/practice";
    let config = send(participant, "", "GET", "/runtime-config.json", Value::Null).await?;
    let mut tokens = Vec::new();
    for _ in 0..seats {
        let seat = send(participant, "", "POST", take, json!({})).await?;
        expect(
            "the page promises",
            &config["practiceMinutes"],
            &seat["minutes"],
        )?;
        let key = field(&seat, "/teamLoginKey")?;
        let session = send(
            participant,
            &key,
            "POST",
            "/api/portal/session",
            Value::Null,
        )
        .await?;
        tokens.push(field(&session, "/token")?);
    }
    let (status, answer) = exchange(participant, "", "POST", take, json!({})).await?;
    let full = json!([status, answer["kind"]]);
    expect("one more is told", &full, &json!([503, "practice_full"]))?;
    let began = Instant::now();
    for token in &tokens {
        loop {
            let me = send(participant, token, "GET", "/api/portal/me", Value::Null).await?;
            if me["eventGate"]["kind"] == "ok" && me["problems"][0]["status"] == "COMPLETE" {
                break;
            }
            if began.elapsed() > PATIENCE {
                fail!("The practice did not start: {me}");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    println!("  played after {:.1} s", began.elapsed().as_secs_f64());
    let path = "/api/portal/me/coordination/op";
    let ready = json!({ "op": { "kind": "ready" } });
    send(participant, &tokens[0], "POST", path, ready).await?;
    Ok(())
}

/// Sends a request to a service of AWS with the team's own temporary credentials.
async fn ask(
    host: &Site,
    event: &Event,
    service: &str,
    path: &str,
    input: Value,
) -> Result<(u16, Value)> {
    let (_, jobs) = event.state(host).await?;
    let job = field(&json!(jobs), "/0/jobId")?;
    let from = format!("/me/cli-credentials?jobId={job}");
    let issued = event.play(host, 0, &from, Value::Null).await?;
    let issued = &issued["credentials"];
    let credentials = Credentials {
        access_key_id: field(issued, "/accessKeyId")?,
        secret_access_key: field(issued, "/secretAccessKey")?,
        session_token: Some(field(issued, "/sessionToken")?),
        expiration: None,
    };
    let region = field(issued, "/region")?;
    // Only a Simulator has an address of its own.
    let endpoint = match issued["endpointUrl"].as_str() {
        Some(endpoint) => endpoint.to_owned(),
        None => format!("https://{service}.{region}.amazonaws.com"),
    };
    let url = Url::parse(&endpoint).map_err(io)?;
    let request = Request::post(url.join(path).map_err(io)?, input.to_string());
    let request = match service {
        "ssm" => request
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", "AmazonSSM.GetParameter"),
        _ => request.header("content-type", "application/json"),
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io)?;
    let now = i64::try_from(now.as_millis()).map_err(io)?;
    receive(sign(request, &credentials, &region, service, now)?).await
}

async fn parameter(host: &Site, event: &Event, name: &str) -> Result<(u16, Value)> {
    ask(host, event, "ssm", "/", json!({ "Name": name })).await
}

const ACCOUNTS: &str = "/api/admin/competitor-accounts";

/// Registers the account of the Simulator.
pub async fn register(host: &Site) -> Result<()> {
    let account = json!({
        "awsAccountId": SIMULATED, "competitorRoleName": "TenkaCloud-SimulatorDeploy-Role",
    });
    host.organize("POST", ACCOUNTS, account).await?;
    verify(host).await
}

pub async fn verify(host: &Site) -> Result<()> {
    let path = format!("{ACCOUNTS}/{}/verify", host.account);
    host.organize("POST", &path, Value::Null).await.map(drop)
}

pub async fn hello(host: &Site) -> Result<Event> {
    let event = Event::create(host, HELLO).await?;
    let problem = event.problem(host, 0).await?;
    let name = field(&problem, "/stackOutputs/ParameterName")?;
    let (status, answer) = parameter(host, &event, &name).await?;
    expect(
        "the team reads its parameter with",
        &json!(status),
        &json!(200),
    )?;
    let (status, _) = parameter(host, &event, "/outside/hello").await?;
    expect(
        "another parameter is refused with",
        &json!(status),
        &json!(400),
    )
    .or_else(|_| {
        expect(
            "another parameter is refused with",
            &json!(status),
            &json!(403),
        )
    })?;
    event.submit(host, 0, "TC{wrong}").await?;
    let solved = event
        .submit(host, 0, &field(&answer, "/Parameter/Value")?)
        .await?;
    expect("the answer is", &solved["kind"], &json!("ok"))?;
    Ok(event)
}

/// Lets the function read what the team may not.
pub async fn viewer(host: &Site) -> Result<Event> {
    let event = Event::create(host, VIEWER).await?;
    let problem = event.problem(host, 0).await?;
    let output = |name: &str| field(&problem, &format!("/stackOutputs/{name}"));
    let name = format!("/{}/internal/release-token", output("NamePrefix")?);
    let (status, _) = parameter(host, &event, &name).await?;
    if status == 200 {
        fail!("The team reads the internal value by itself.");
    }
    let function = output("FunctionName")?;
    let path = format!("/2015-03-31/functions/{function}/invocations");
    let (status, answer) = ask(host, &event, "lambda", &path, json!({ "name": name })).await?;
    if status != 200 {
        fail!("The function answers with {status}: {answer}");
    }
    let solved = event.submit(host, 0, &field(&answer, "/value")?).await?;
    expect("the value is", &solved["kind"], &json!("ok"))?;
    Ok(event)
}

/// An exercise that a browser entered by its access link.
struct Entered {
    /// Where the link led to.
    page: Url,
    cookie: String,
}

impl Entered {
    async fn by(link: &str) -> Result<Self> {
        let link = Url::parse(link).map_err(io)?;
        let entered = Self::ask(Request::get(link.clone())).await?;
        let header = |name| entered.header_value(name).unwrap_or_default();
        let cookie = header("set-cookie").split(';').next().unwrap_or_default();
        Ok(Self {
            page: link.join(header("location")).map_err(io)?,
            cookie: cookie.to_owned(),
        })
    }

    async fn ask(request: Request) -> Result<Response> {
        let address = request.url.socket_addrs(|| None).map_err(io)?[0];
        DirectTransport::new().send_to(address, request).await
    }

    fn post(&self, path: &str, kind: &str, body: &str) -> Result<Request> {
        let url = self.page.join(path).map_err(io)?;
        Ok(Request::post(url, body)
            .header("content-type", kind)
            .header("origin", self.page.origin().ascii_serialization())
            .header("cookie", self.cookie.clone()))
    }
}

/// Makes the three people of the reception app smile, as its page does it.
pub async fn page(host: &Site) -> Result<Event> {
    let event = Event::create(host, PAGE).await?;
    let problem = event.problem(host, 0).await?;
    let entered = Entered::by(&field(&problem, "/stackOutputs/PlayUrl")?).await?;
    let request = Request::get(entered.page.clone()).header("cookie", entered.cookie.clone());
    let shown = Entered::ask(request).await?;
    let kind = shown.header_value("content-type").unwrap_or_default();
    let kind = json!([shown.status, kind]);
    expect(
        "the page answers",
        &kind,
        &json!([200, "text/html; charset=utf-8"]),
    )?;
    let moves = [
        json!({ "do": "start" }),
        json!({ "do": "set", "key": "recordDeletable", "value": false }),
        json!({ "do": "set", "key": "お名前", "value": "READ" }),
        json!({ "do": "update" }),
    ];
    let mut answer = Value::Null;
    for mut next in moves {
        next["ticket"] = answer["ticket"].take();
        let request = entered.post("", "application/json", &next.to_string())?;
        let (status, state) = receive(request).await?;
        if status != 200 {
            fail!("The page answered {status}: {state}");
        }
        answer = state;
    }
    let solved = event.submit(host, 0, &field(&answer, "/code")?).await?;
    expect("the code of the page is", &solved["kind"], &json!("ok"))?;
    Ok(event)
}

/// Follows the access link and logs in the way the exercise teaches.
async fn injected_flag(link: &str) -> Result<String> {
    let form = "application/x-www-form-urlencoded";
    let login = Entered::by(link).await?;
    let login = login.post("/login", form, "username=admin%27+--&password=x")?;
    let (status, answer) = receive(login).await?;
    if status != 200 {
        fail!("The exercise answered {status}: {answer}");
    }
    field(&answer, "/flag")
}

pub async fn docker(host: &Site) -> Result<Event> {
    let event = Event::create(host, DOCKER).await?;
    let flags = [
        running(host, &event, 0).await?,
        running(host, &event, 1).await?,
    ];
    if flags[0] == flags[1] {
        fail!("Both teams have the same flag.");
    }
    let foreign = event.submit(host, 0, &flags[1]).await?;
    expect(
        "the other team's flag is",
        &foreign["kind"],
        &json!("wrong"),
    )?;
    let own = event.submit(host, 0, &flags[0]).await?;
    expect("the team's own flag is", &own["kind"], &json!("ok"))?;
    Ok(event)
}

/// The application of this machine that `local` wrote, started by its own command.
pub async fn application(host: &Site) -> Result<Event> {
    let event = Event::create(host, APPLICATION).await?;
    let problem = event.problem(host, 0).await?;
    let log = problem["deployLog"]["entries"].as_array().map(Vec::len);
    if log.is_none_or(|entries| entries == 0) {
        fail!("The team does not see how the stacks were deployed: {problem}");
    }
    let guess = event.submit(host, 0, "$(touch owned)").await?;
    expect("a wrong stack name is", &guess["kind"], &json!("wrong"))?;
    let name = event.submit(host, 0, STACK).await?;
    expect("the stack's name is", &name["kind"], &json!("ok"))?;
    Ok(event)
}

/// Starts the team's containers unless they run, and solves the exercise in them.
pub async fn running(host: &Site, event: &Event, team: usize) -> Result<String> {
    let began = Instant::now();
    let path = format!("/me/problems/{DOCKER}/container/start");
    if event.problem(host, team).await?["stackOutputs"]["Web"].is_null() {
        event.play(host, team, &path, json!({})).await?;
    }
    loop {
        let problem = event.problem(host, team).await?;
        if let Some(link) = problem["stackOutputs"]["Web"].as_str() {
            println!(
                "  team {team} plays after {:.1} s",
                began.elapsed().as_secs_f64()
            );
            return injected_flag(link).await;
        }
        if began.elapsed() > PATIENCE {
            fail!("The containers did not start: {problem}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
