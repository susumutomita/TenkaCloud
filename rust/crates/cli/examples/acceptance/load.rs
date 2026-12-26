//! 100 people at once on the Workers, with as much delay to the database as a network has. Each
//! of them asks as often as the participants' page does, and teams move at the same moment.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{JoinSet, spawn_local};
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until, timeout_at};

use crate::event::{BATTLE, Site, exchange, field, send};
use crate::{PATIENCE, io};

/// How often the page of one participant asks for what.
const PAGE: [(&str, Duration); 4] = [
    ("me/coordination/projection", Duration::from_secs(5)),
    ("me", Duration::from_secs(30)),
    ("leaderboard/score-events", Duration::from_secs(30)),
    ("me/notifications", Duration::from_secs(60)),
];
/// Each team moves this often, all of them together.
const MOVES: Duration = Duration::from_secs(10);
const DELAY: Duration = Duration::from_millis(10);
/// What the issue asks for: lists within half a second, submissions within one.
const READ_LIMIT: f64 = 500.0;
const MOVE_LIMIT: f64 = 1_000.0;

/// The way to a server that is not on this machine.
pub struct Way {
    pub port: u16,
    /// How many bytes went it, in both directions.
    pub transferred: Rc<Cell<u64>>,
}

/// Listens on a port of its own and forwards to `target`, each way later by [`DELAY`].
pub async fn distant(target: u16) -> Result<Way> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(io)?;
    let port = listener.local_addr().map_err(io)?.port();
    let transferred = Rc::<Cell<u64>>::default();
    let counter = Rc::clone(&transferred);
    spawn_local(async move {
        while let Ok((near, _)) = listener.accept().await {
            let counter = Rc::clone(&counter);
            spawn_local(async move {
                let Ok(far) = TcpStream::connect((Ipv4Addr::LOCALHOST, target)).await else {
                    return;
                };
                // Small packets are answers that somebody waits for.
                let _ = (near.set_nodelay(true), far.set_nodelay(true));
                let (near_reader, near_writer) = near.into_split();
                let (far_reader, far_writer) = far.into_split();
                spawn_local(forward(near_reader, far_writer, Rc::clone(&counter)));
                forward(far_reader, near_writer, counter).await;
            });
        }
    });
    Ok(Way { port, transferred })
}

async fn forward(
    mut from: impl AsyncReadExt + Unpin + 'static,
    mut to: impl AsyncWriteExt + Unpin,
    counter: Rc<Cell<u64>>,
) {
    let (sender, mut receiver) = mpsc::channel::<(Instant, Vec<u8>)>(1_024);
    spawn_local(async move {
        let mut buffer = vec![0; 64 << 10];
        while let Ok(read @ 1..) = from.read(&mut buffer).await {
            counter.set(counter.get() + read as u64);
            let part = (Instant::now() + DELAY, buffer[..read].to_vec());
            if sender.send(part).await.is_err() {
                break;
            }
        }
    });
    while let Some((due, part)) = receiver.recv().await {
        sleep_until(due).await;
        if to.write_all(&part).await.is_err() {
            break;
        }
    }
}

/// What was asked, how long each answer took in milliseconds, and what else came back.
#[derive(Default)]
struct Measured {
    taken: RefCell<BTreeMap<&'static str, Vec<f64>>>,
    failures: RefCell<BTreeMap<String, usize>>,
}

impl Measured {
    async fn ask(
        &self,
        origin: &str,
        token: &str,
        what: &'static str,
        body: Value,
    ) -> Result<(u16, Value)> {
        let method = if body.is_null() { "GET" } else { "POST" };
        let path = format!("/api/portal/{what}");
        let began = Instant::now();
        let (status, answer) = exchange(origin, token, method, &path, body).await?;
        let taken = began.elapsed().as_secs_f64() * 1_000.0;
        self.taken.borrow_mut().entry(what).or_default().push(taken);
        // A move that comes too late is one that the rules refuse.
        if status >= 300 && !(method == "POST" && status == 422) {
            let failure = format!("{what} answered {status}: {}", answer["message"]);
            *self.failures.borrow_mut().entry(failure).or_default() += 1;
        }
        Ok((status, answer))
    }

    fn report(&self) -> Result<()> {
        let mut slow = false;
        for (what, taken) in self.taken.borrow_mut().iter_mut() {
            taken.sort_by(f64::total_cmp);
            let at = |share: f64| taken[((taken.len() - 1) as f64 * share).round() as usize];
            println!(
                "  {what}: {} answers, p50 {:.0} ms, p95 {:.0} ms, p99 {:.0} ms, longest {:.0} ms",
                taken.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.0)
            );
            let limit = if what.ends_with("/op") {
                MOVE_LIMIT
            } else {
                READ_LIMIT
            };
            slow |= at(0.95) > limit;
        }
        let failures = self.failures.borrow();
        if !failures.is_empty() {
            fail!("Some requests failed: {failures:#?}");
        }
        if slow {
            fail!("The slowest twentieth is slower than the issue allows.");
        }
        Ok(())
    }
}

/// One event of an organization, with its teams signed in.
pub struct Match {
    teams: Vec<Team>,
}

struct Team {
    id: String,
    token: String,
    /// The orders that the service said were done by this team's own moves.
    done: Rc<RefCell<HashSet<String>>>,
}

impl Match {
    pub async fn begin(site: &Site, teams: usize) -> Result<Self> {
        let slugs = (0..teams).map(|team| json!({ "internalSlug": format!("team-{team}") }));
        let event = json!({
            "name": "Load", "problems": [{ "problemId": BATTLE }],
            "teams": slugs.collect::<Vec<_>>(),
        });
        let created = site.organize("POST", "/api/events", event).await?;
        let path = format!("/api/events/{}", field(&created, "/eventId")?);
        let began = Instant::now();
        site.organize("POST", &format!("{path}/deploy"), json!({}))
            .await?;
        while site.organize("GET", &path, Value::Null).await?["status"] != "READY" {
            if began.elapsed() > PATIENCE {
                fail!("The event of {teams} teams was not prepared.");
            }
            sleep(Duration::from_millis(200)).await;
        }
        println!(
            "  {teams} teams are ready after {:.1} s",
            began.elapsed().as_secs_f64()
        );
        let schedule = json!({ "startNow": true });
        site.organize("PATCH", &format!("{path}/schedule"), schedule)
            .await?;
        let mut signed_in = Vec::new();
        for team in created["teams"].as_array().into_iter().flatten() {
            let login = field(team, "/teamLoginKey")?;
            let target = "/api/portal/session";
            let session = send(&site.participant, &login, "POST", target, Value::Null).await?;
            let token = field(&session, "/token")?;
            let ready = json!({ "op": { "kind": "ready" } });
            let operate = "/api/portal/me/coordination/op";
            send(&site.participant, &token, "POST", operate, ready).await?;
            signed_in.push(Team {
                id: field(team, "/teamId")?,
                token,
                done: Rc::default(),
            });
        }
        Ok(Self { teams: signed_in })
    }
}

fn orders(view: &Value) -> impl Iterator<Item = &Value> {
    let orders = view.pointer("/projection/myContracts");
    orders.and_then(Value::as_array).into_iter().flatten()
}

fn can_leak(order: &Value) -> bool {
    let methods = order["allowedMethods"].as_array();
    order["status"] == "open"
        && methods.is_some_and(|methods| methods.iter().any(|method| method == "leak"))
}

/// `people` in each team of all `matches`, spread over `origins`, for `time`.
pub async fn hold(
    matches: &[Match],
    origins: &[String],
    people: usize,
    time: Duration,
) -> Result<()> {
    let measured = Rc::new(Measured::default());
    let began = Instant::now();
    let end = began + time;
    let mut everybody = JoinSet::new();
    let person = Cell::new(0);
    let count = matches.iter().map(|each| each.teams.len()).sum::<usize>() * people;
    let origin = || origins[person.get() % origins.len()].clone();
    for team in matches.iter().flat_map(|each| &each.teams) {
        for _ in 0..people {
            person.set(person.get() + 1);
            for (what, every) in PAGE {
                let (origin, token) = (origin(), team.token.clone());
                let measured = Rc::clone(&measured);
                // Nobody opened the page at the same moment.
                let first = began + every.mul_f64(person.get() as f64 / count as f64);
                everybody.spawn_local(async move {
                    let mut ticks = interval_at(first, every);
                    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
                    while timeout_at(end, ticks.tick()).await.is_ok() {
                        measured.ask(&origin, &token, what, Value::Null).await?;
                    }
                    Ok::<_, Fault>(())
                });
            }
        }
        // One of them answers, together with everybody else's first one.
        let (origin, token, done) = (origin(), team.token.clone(), Rc::clone(&team.done));
        let measured = Rc::clone(&measured);
        everybody.spawn_local(async move {
            let mut ticks = interval_at(began + MOVES, MOVES);
            while timeout_at(end, ticks.tick()).await.is_ok() {
                let what = "me/coordination/projection";
                let (_, view) = measured.ask(&origin, &token, what, Value::Null).await?;
                let Some(order) = orders(&view).find(|order| can_leak(order)) else {
                    continue;
                };
                let order = field(order, "/id")?;
                let op = json!({ "op": { "kind": "leak", "contractId": order } });
                let what = "me/coordination/op";
                if measured.ask(&origin, &token, what, op).await?.0 == 200 {
                    done.borrow_mut().insert(order);
                }
            }
            Ok(())
        });
    }
    while let Some(ended) = everybody.join_next().await {
        ended.map_err(io)??;
    }
    let asked: usize = measured.taken.borrow().values().map(Vec::len).sum();
    println!(
        "  {count} people for {:.0} s, {:.1} requests per second",
        time.as_secs_f64(),
        asked as f64 / began.elapsed().as_secs_f64()
    );
    measured.report()?;
    let mut moves = 0;
    for team in matches.iter().flat_map(|each| &each.teams) {
        let target = "/api/portal/me/coordination/projection";
        let view = send(&origins[0], &team.token, "GET", target, Value::Null).await?;
        for order in team.done.borrow().iter() {
            moves += 1;
            // The rules forget old orders, but they never open one again.
            let kept = orders(&view).find(|each| each["id"] == **order);
            if kept.is_some_and(|kept| kept["status"] != "completed") {
                fail!("The move of {} on {order} was lost: {kept:?}", team.id);
            }
        }
    }
    println!("  {moves} accepted moves are all there");
    Ok(())
}

/// Processor time that a process used up to now, in milliseconds.
pub fn processor_ms(process: u32) -> Result<f64> {
    let status = std::fs::read_to_string(format!("/proc/{process}/stat")).map_err(io)?;
    // The name in parentheses may hold anything; user and system time are the 14th and 15th field.
    let fields = status
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace());
    let ticks = fields.into_iter().flatten().skip(11).take(2);
    let ticks: f64 = ticks.filter_map(|field| field.parse::<f64>().ok()).sum();
    Ok(ticks * 1_000.0 / rustix::param::clock_ticks_per_second() as f64)
}

/// The most memory that a process held at a time up to now, in megabytes.
pub fn peak_memory(process: u32) -> Result<f64> {
    let status = std::fs::read_to_string(format!("/proc/{process}/status"));
    let status = status.map_err(io)?;
    let peak = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let peak = peak.and_then(|peak| peak.trim().strip_suffix("kB"));
    match peak.and_then(|kilobytes| kilobytes.trim().parse::<f64>().ok()) {
        Some(kilobytes) => Ok(kilobytes / 1e3),
        None => fail!("The memory of a process is missing in {status}"),
    }
}
