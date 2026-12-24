//! Several processes host one organization on one shared database.

#[path = "../../replica/tests/support/mod.rs"]
mod shared;
#[path = "../../cloud/tests/support/mod.rs"]
mod stage;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::{LocalBoxFuture, join_all};
use serde_json::{Map, Value, json};
use tenkacloud_cloud::{ConnectParts, SimulatorHosting, stack_catalog};
use tenkacloud_core::api::{ApiRequest, ApiResponse};
use tenkacloud_core::auth::claimed_tenant;
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::{Problem, Runtime};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_replica::waiting;
use tenkacloud_worker::{Machine, NoContainers, Organization, Runtimes};
use tokio::task::{LocalSet, yield_now};
use tokio::time::Instant;

use shared::Shared;
use stage::simulator::{ACCOUNT, Simulator};
use stage::{NoProbe, START, refusal, request, settings, snapshot};

const HELLO: &str = "hello-world";
const DUEL: &str = "crypto-battle";
const UPTIME: &str = "hello-world-battle";
const MASTER_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Time stands still unless every task waits for it.
struct Clock {
    zero: Instant,
    log: RefCell<Vec<String>>,
}

impl Platform for Clock {
    fn now(&self) -> i64 {
        START + i64::try_from(self.zero.elapsed().as_millis()).expect("time")
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).expect("random bytes");
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {
        panic!("a process of a shared service keeps no work of its own");
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        panic!("a shared service has no ports of its own");
    }
}

/// Counts moves; every tick is a move of nobody, so a lost or repeated one shows.
struct Counting;

impl HostPlugin for Counting {
    fn state_schema_version(&self) -> i64 {
        1
    }
    fn ticks_on_request(&self) -> bool {
        true
    }
    fn initial_state(&self, context: &Value) -> Result<Value> {
        Ok(
            json!({ "secret": context["matchSecret"], "ticks": [], "scores": {
            "teams": context["teamIds"],
        }, "moves": [] }),
        )
    }
    fn tick(&self, state: &Value, elapsed_ms: i64, _timing: Option<&Value>) -> Result<Value> {
        let mut state = state.clone();
        let ticks = state["ticks"].as_array_mut().expect("ticks");
        if ticks.last().and_then(Value::as_i64) != Some(elapsed_ms) {
            ticks.push(elapsed_ms.into());
        }
        Ok(state)
    }
    fn dispatch(
        &self,
        state: &Value,
        team_id: &str,
        operation: &Value,
    ) -> Result<std::result::Result<Value, String>> {
        let mut state = state.clone();
        let moves = state["moves"].as_array_mut().expect("moves");
        moves.push(json!([team_id, operation["n"]]));
        Ok(Ok(state))
    }
    fn project_for_team(&self, state: &Value, _team_id: &str) -> Result<Value> {
        Ok(state.clone())
    }
    fn team_scores(&self, state: &Value) -> Result<Option<Map<String, Value>>> {
        let moves = state["moves"].as_array().expect("moves");
        let teams = state["scores"]["teams"].as_array().expect("teams");
        let score = |team: &Value| moves.iter().filter(|each| each[0] == *team).count();
        let scores = teams.iter().map(|team| {
            let name = team.as_str().expect("team").to_owned();
            (name, score(team).into())
        });
        Ok(Some(scores.collect()))
    }
    fn migrate_state(&self, _state: &Value, _from_version: i64) -> Result<Option<Value>> {
        Ok(None)
    }
}

struct Plugins;

impl PluginLoader for Plugins {
    fn load(&self, _definition: &str) -> Result<Rc<dyn HostPlugin>> {
        Ok(Rc::new(Counting))
    }
}

fn duel() -> Problem {
    let definition = json!({ "kind": "coordination", "metadata": {} });
    Problem {
        runtime: Some(Runtime::Coordination),
        ..serde_json::from_value(json!({
            "problemId": DUEL, "name": "Duel", "definition": definition.to_string(),
        }))
        .expect("problem")
    }
}

/// The shared database, the outside world, and the clock that every process sees.
struct Service {
    shared: Rc<Shared>,
    simulator: Rc<Simulator>,
    clock: Rc<Clock>,
}

impl Service {
    async fn start(battle: bool) -> Result<Self> {
        let clock = Rc::new(Clock {
            zero: Instant::now(),
            log: RefCell::default(),
        });
        let service = Self {
            shared: Shared::with(&["acme", "other"]).await?,
            simulator: if battle {
                Simulator::with_battle(Rc::clone(&clock) as _)
            } else {
                Simulator::new(Rc::clone(&clock) as _)
            },
            clock,
        };
        // The Simulator's own preparation, which is not what these tests are about.
        service.process("acme").await?;
        service.simulator.take();
        Ok(service)
    }

    /// A process that has not served anything yet.
    async fn process(&self, organization: &str) -> Result<Organization> {
        let machine = Machine {
            remote: Rc::clone(&self.shared) as _,
            platform: Rc::clone(&self.clock) as _,
            transport: Rc::clone(&self.simulator) as _,
        };
        Organization::open(&machine, organization, MASTER_KEY, async |parts| {
            let external_id = || Ok("tenkacloud-fixture-external-id".to_owned());
            let connect = ConnectParts {
                external_id: &external_id,
                platform: Rc::clone(&parts.platform),
                transport: Rc::clone(&parts.transport),
            };
            let hosting = SimulatorHosting::connect(&settings(), &connect).await?;
            let teams = Rc::clone(&parts.store);
            let stacks = hosting.engine(
                stack_catalog(&[snapshot()], hosting.features())?,
                Rc::new(move |job| teams.team(&job.team_id)),
            );
            let engine = CompetitionEngine::new(CompetitionParts {
                docker: Rc::new(NoContainers),
                offers_docker: false,
                cloud: Some(Rc::new(stacks)),
                battles: vec![duel()],
                plugins: Rc::new(Plugins),
                submissions: Vec::new(),
                warnings: Vec::new(),
            })?;
            Ok(Runtimes {
                engine: Rc::new(engine),
                public_probe: Rc::new(NoProbe),
                account_connection: Some(hosting.account_connection()),
            })
        })
        .await
    }

    fn failures(&self) -> Vec<String> {
        let log = self.clock.log.borrow();
        let failures = log.iter().filter(|line| !line.starts_with("WARNING"));
        failures.cloned().collect()
    }
    async fn later(&self, milliseconds: u64) {
        self.clock.sleep(milliseconds).await;
    }
    /// The lease of a process that ended runs out by the database's clock, not by this one.
    fn expire(&self) -> Result<()> {
        let expire = "UPDATE tenkacloud_organizations SET held_until=0";
        self.shared.database.query(expire, params![]).map(drop)
    }
    /// How many stacks were asked for, and what became of them.
    fn stacks(&self) -> (usize, Vec<String>) {
        let asked = self.simulator.made("CreateStack").len();
        (asked, self.simulator.statuses())
    }
}

use tenkacloud_core::db::SqlDatabase as _;

/// The organizer and two teams of one event.
struct Game {
    organizer: String,
    event: String,
    teams: Vec<(String, String)>,
}

async fn admin(
    process: &Organization,
    organizer: &str,
    method: &str,
    path: &str,
    body: Value,
) -> Result<ApiResponse> {
    let body = (!body.is_null()).then_some(body);
    process.admin(request(method, path, organizer, body)).await
}

async fn sign_in(process: &Organization) -> Result<String> {
    let key = process
        .run(|host| async { host.rotate_organizer_key() })
        .await?;
    assert_eq!(claimed_tenant(&key).as_deref(), Some("acme"));
    let login = request("POST", "/host/login", "", Some(json!({ "key": key })));
    let session = process.admin(login).await?.body;
    let organizer = session["accessToken"].as_str().expect("token").to_owned();
    assert_eq!(claimed_tenant(&organizer).as_deref(), Some("acme"));
    Ok(organizer)
}

impl Game {
    async fn create(process: &Organization, problem: &str) -> Result<Self> {
        let organizer = sign_in(process).await?;
        let mut account = Value::Null;
        if problem != DUEL {
            let accounts = "/admin/competitor-accounts";
            let body = json!({ "awsAccountId": ACCOUNT });
            admin(process, &organizer, "POST", accounts, body).await?;
            let verify = format!("{accounts}/{ACCOUNT}/verify");
            admin(process, &organizer, "POST", &verify, Value::Null).await?;
            account = ACCOUNT.into();
        }
        let team = |slug: &str| match &account {
            Value::Null => json!({ "internalSlug": slug }),
            account => json!({ "internalSlug": slug, "awsAccountId": account }),
        };
        let body = json!({
            "name": "Match",
            "teams": [team("red"), team("blue")],
            "problems": [{ "problemId": problem }],
        });
        let created = admin(process, &organizer, "POST", "/events", body)
            .await?
            .body;
        let mut teams = Vec::new();
        for team in created["teams"].as_array().expect("teams") {
            let key = team["teamLoginKey"].as_str().expect("key");
            let exchange = request("POST", "/portal/session", key, None);
            let session = process.participant(exchange).await?.body;
            let session = session["token"].as_str().expect("token").to_owned();
            for credential in [key, &session] {
                assert_eq!(claimed_tenant(credential).as_deref(), Some("acme"));
            }
            let id = team["teamId"].as_str().expect("id").to_owned();
            teams.push((id, session));
        }
        Ok(Self {
            organizer,
            event: created["eventId"].as_str().expect("id").to_owned(),
            teams,
        })
    }

    async fn ask(
        &self,
        process: &Organization,
        method: &str,
        rest: &str,
        body: Value,
    ) -> Result<ApiResponse> {
        let path = format!("/events/{}{rest}", self.event);
        admin(process, &self.organizer, method, &path, body).await
    }
    async fn status(&self, process: &Organization) -> Result<(String, Vec<String>)> {
        let event = self.ask(process, "GET", "", Value::Null).await?.body;
        let jobs = process
            .run(|host| async { host.store.event_jobs(&self.event) })
            .await?;
        let states = jobs.iter().map(|job| job.status.as_str().to_owned());
        let status = event["status"].as_str().expect("status").to_owned();
        Ok((status, states.collect()))
    }
    async fn begin(&self, process: &Organization) -> Result<()> {
        let now = json!({ "startNow": true });
        self.ask(process, "PATCH", "/schedule", now).await.map(drop)
    }
    fn portal(&self, team: usize, method: &str, path: &str, body: Option<Value>) -> ApiRequest {
        request(method, path, &self.teams[team].1, body)
    }
}

fn hosting(test: impl AsyncFnOnce(Service) -> Result<()>) {
    hosting_with(false, test);
}

fn hosting_with(battle: bool, test: impl AsyncFnOnce(Service) -> Result<()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    let result = LocalSet::new().block_on(&runtime, async {
        test(Service::start(battle).await?).await
    });
    result.unwrap_or_else(|error| panic!("{error}"));
}

fn conflict<T>(result: Result<T>) -> bool {
    refusal(result).0.1 == "concurrent_change"
}

#[test]
fn a_deployment_goes_on_where_another_process_stopped() {
    hosting(async |service| {
        let first = service.process("acme").await?;
        let game = Game::create(&first, HELLO).await?;
        service.simulator.take();
        let deploy = game.ask(&first, "POST", "/deploy", Value::Null).await?;
        assert_eq!(deploy.status, 202);
        // Accepting is all that the request did, and everybody knows what was accepted.
        assert_eq!(service.stacks().0, 0);
        let second = service.process("acme").await?;
        let waits = game.status(&second).await?;
        assert_eq!(waits.0, "DEPLOYING");
        assert_eq!(waits.1, ["PENDING", "PENDING"]);
        let ((status, _), message) = refusal(game.ask(&second, "DELETE", "", Value::Null).await);
        assert_eq!(status, 409);
        assert!(message.contains("being prepared"), "{message}");
        // The stacks exist, but the process ends before it learns that.
        let simulator = Rc::clone(&service.simulator);
        service.simulator.on(move |call| {
            let created = call.operation == "CreateStack";
            if created {
                let tag = call.field("Tags.member.1.Value");
                simulator.seed(call.field("StackName"), &[("tenkacloud:job", tag)]);
            }
            async move {
                if created {
                    std::future::pending::<()>().await;
                }
                None
            }
        });
        let until = service.clock.now() + 20_000;
        first.attend(until).await?;
        assert_eq!(service.clock.now(), until);
        assert_eq!(service.stacks(), (2, vec!["CREATE_COMPLETE".to_owned(); 2]));
        assert_eq!(
            game.status(&second).await?.1,
            ["IN_PROGRESS", "IN_PROGRESS"]
        );
        service.simulator.heal();
        assert_eq!(waiting(&*service.shared, 10).await?.len(), 2);
        second.attend(service.clock.now() + 60_000).await?;
        assert_eq!(service.stacks().0, 2);
        let ready = game.status(&first).await?;
        assert_eq!(ready.0, "READY");
        assert_eq!(ready.1, ["COMPLETE", "COMPLETE"]);
        // Nothing happens by itself any more, so nobody has to look again.
        assert_eq!(waiting(&*service.shared, 10).await?, ["other"]);
        assert_eq!(service.failures(), Vec::<String>::new());
        Ok(())
    });
}

#[test]
fn a_removal_goes_on_where_another_process_stopped() {
    hosting(async |service| {
        let (first, second) = (
            service.process("acme").await?,
            service.process("acme").await?,
        );
        let game = Game::create(&first, HELLO).await?;
        game.ask(&first, "POST", "/deploy", Value::Null).await?;
        first.attend(service.clock.now() + 60_000).await?;
        game.ask(&second, "DELETE", "", Value::Null).await?;
        // The first deletion is confirmed; the second one is asked for, but never answered.
        let asked = Rc::new(std::cell::Cell::new(0));
        let count = Rc::clone(&asked);
        service.simulator.on(move |call| {
            if call.operation == "DeleteStack" {
                count.set(count.get() + 1);
            }
            let lost = call.operation == "DeleteStack" && count.get() == 2;
            async move {
                if lost {
                    std::future::pending::<()>().await;
                }
                None
            }
        });
        // This process ends without a word, so its lease has to run out first.
        let until = service.clock.now() + 20_000;
        let mut ended = Box::pin(second.attend(i64::MAX));
        while service.clock.now() < until {
            let step = futures_util::future::select(&mut ended, service.clock.sleep(1_000));
            let _ = step.await;
        }
        std::mem::forget(ended);
        let mut states = game.status(&first).await?.1;
        states.sort();
        assert_eq!(states, ["DELETED", "DELETING"]);
        service.simulator.heal();
        first.attend(service.clock.now() + 60_000).await?;
        states = game.status(&first).await?.1;
        states.sort();
        assert_eq!(states, ["DELETED", "DELETING"], "the lease is held");
        service.expire()?;
        first.attend(service.clock.now() + 60_000).await?;
        let (status, states) = game.status(&first).await?;
        assert_eq!((status.as_str(), states.len()), ("TEARDOWN", 2));
        assert!(states.iter().all(|state| state == "DELETED"));
        let stacks = service.stacks();
        assert_eq!(stacks, (2, vec!["DELETE_COMPLETE".to_owned(); 2]));
        Ok(())
    });
}

#[test]
fn one_answer_scores_once_however_many_processes_take_it() {
    hosting(async |service| {
        let processes = join_all((0..3).map(|_| service.process("acme"))).await;
        let processes = processes.into_iter().collect::<Result<Vec<_>>>()?;
        let game = Game::create(&processes[0], HELLO).await?;
        game.ask(&processes[0], "POST", "/deploy", Value::Null)
            .await?;
        processes[0].attend(service.clock.now() + 60_000).await?;
        game.begin(&processes[1]).await?;
        let flag = service.simulator.exercises()[0]
            .outputs
            .iter()
            .find(|(key, _)| key == "ParameterValue")
            .map(|(_, value)| value.clone())
            .expect("flag");
        let submit = |index: usize| {
            let body = json!({ "problemId": HELLO, "flag": flag });
            let mut submission = game.portal(0, "POST", "/portal/me/submit-flag", Some(body));
            // Browsers repeat a request under its key; others press the button twice.
            submission.nonce = index
                .is_multiple_of(2)
                .then(|| "one-request-key".to_owned());
            processes[index % 3].participant(submission)
        };
        let answers = join_all((0..18).map(submit)).await;
        let accepted = answers.iter().filter(|answer| answer.is_ok()).count();
        assert!(accepted > 0);
        let view = game.portal(0, "GET", "/portal/me/score-events", None);
        for process in &processes {
            let events = process.participant(view.clone()).await?.body;
            let solved = events["entries"].as_array().expect("entries").iter();
            assert_eq!(solved.filter(|entry| entry["source"] == "flag").count(), 1);
        }
        Ok(())
    });
}

#[test]
fn a_battle_keeps_every_move_and_every_tick_that_anybody_saw() {
    hosting(async |service| {
        let (first, second) = (
            service.process("acme").await?,
            service.process("acme").await?,
        );
        let game = Game::create(&first, DUEL).await?;
        game.ask(&first, "POST", "/deploy", Value::Null).await?;
        first.attend(service.clock.now() + 60_000).await?;
        assert_eq!(game.status(&second).await?.0, "READY");
        game.begin(&first).await?;
        service.later(10_000).await;
        let look = async |process: &Organization| {
            let view = game.portal(0, "GET", "/portal/me/coordination/projection", None);
            Ok::<_, Fault>(process.participant(view).await?.body["projection"].clone())
        };
        let seen = look(&first).await?;
        // Another process shows the same moment, for as long as it is fresh.
        service.later(1_000).await;
        assert_eq!(look(&second).await?, seen);
        service.later(1_000).await;
        let latest = look(&second).await?;
        assert_eq!(latest["ticks"].as_array().map(Vec::len), Some(2));
        assert_eq!(latest["secret"], seen["secret"]);
        // Both teams move at once through both processes.
        let moves = (0..12_usize).map(|n| {
            let body = json!({ "op": { "n": n } });
            let mut request = game.portal(n % 2, "POST", "/portal/me/coordination/op", Some(body));
            request.nonce = Some(format!("move-number-{n}"));
            let process = if n % 3 == 0 { &first } else { &second };
            async move { process.participant(request).await }
        });
        let answers = join_all(moves).await;
        let accepted = answers.iter().filter(|answer| answer.is_ok()).count();
        let others = answers.into_iter().filter(Result::is_err);
        assert!(others.into_iter().all(conflict));
        let end = look(&first).await?;
        assert_eq!(end["moves"].as_array().map(Vec::len), Some(accepted));
        assert!(accepted >= 10, "{accepted}");
        let mut total = 0;
        for (team, _) in &game.teams {
            let score = second
                .run(|host| async { Ok(host.store.team(team)?.score.0) })
                .await?;
            total += score as usize;
        }
        assert_eq!(total, accepted);
        Ok(())
    });
}

#[test]
fn every_minute_is_scored_once_while_processes_take_turns() {
    hosting_with(true, async |service| {
        let (first, second) = (
            service.process("acme").await?,
            service.process("acme").await?,
        );
        let game = Game::create(&first, UPTIME).await?;
        game.ask(&first, "POST", "/deploy", Value::Null).await?;
        first.attend(service.clock.now() + 60_000).await?;
        game.begin(&first).await?;
        for (index, stack) in service.simulator.exercises().iter().enumerate() {
            let hint = stack.outputs.iter().find(|(key, _)| key == "Ec2HostHint");
            let host = &hint.expect("host").1;
            for (slot, url) in [
                ("frontend", format!("http://{host}")),
                ("api", format!("http://{host}:8080")),
            ] {
                let path = format!("/portal/me/problems/{UPTIME}/endpoints/{slot}");
                let register = game.portal(index, "POST", &path, Some(json!({ "url": url })));
                second.participant(register).await?;
            }
        }
        // As the schedule does it: a pass every minute, by whichever process is asked, and now
        // and then two of them.
        let began = service.clock.now().div_euclid(60_000);
        for minute in 0..6 {
            let until = service.clock.now() + 60_000;
            let passes = [first.attend(until), second.attend(until)];
            match minute % 3 {
                0 => first.attend(until - 1).await?,
                1 => second.attend(until).await?,
                _ => {
                    for pass in join_all(passes).await {
                        pass?;
                    }
                }
            }
            service
                .later(u64::try_from(until - service.clock.now()).unwrap_or(0))
                .await;
        }
        let passed = service.clock.now().div_euclid(60_000) - began;
        for (team, _) in &game.teams {
            let (score, minutes) = first
                .run(|host| async {
                    let store = &host.store;
                    let minutes =
                        store.uptime_observations(&game.event, team, UPTIME, 0, i64::MAX)?;
                    Ok((store.team(team)?.score.0, minutes.len()))
                })
                .await?;
            assert!(
                (passed..=passed + 1).contains(&(minutes as i64)),
                "{minutes}"
            );
            assert_eq!(score, 100.0 * minutes as f64);
        }
        assert_eq!(service.failures(), Vec::<String>::new());
        Ok(())
    });
}

#[test]
fn an_organization_cannot_be_reached_through_another_one() {
    hosting(async |service| {
        let (acme, other) = (
            service.process("acme").await?,
            service.process("other").await?,
        );
        let game = Game::create(&acme, DUEL).await?;
        let organizer = request("GET", "/events", &game.organizer, None);
        assert!(acme.admin(organizer.clone()).await.is_ok());
        assert_eq!(refusal(other.admin(organizer).await).0.0, 401);
        let team = game.portal(0, "GET", "/portal/me", None);
        assert!(acme.participant(team.clone()).await.is_ok());
        assert_eq!(refusal(other.participant(team).await).0.0, 401);
        yield_now().await;
        Ok(())
    });
}
