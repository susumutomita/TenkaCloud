//! Several processes host one organization on one shared database.

#[path = "../../replica/tests/support/mod.rs"]
mod shared;
#[path = "../../cloud/tests/support/mod.rs"]
mod stage;
mod support;

use std::rc::Rc;

use futures_util::future::join_all;
use serde_json::{Value, json};
use tenkacloud_cloud::{CloudHosting, ConnectParts, stack_offer};
use tenkacloud_core::api::{ApiRequest, ApiResponse};
use tenkacloud_core::auth::claimed_tenant;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::domain::HostSettings;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_replica::waiting;
use tenkacloud_worker::{Machine, NoContainers, Organization, Runtimes};
use tokio::task::{LocalSet, yield_now};

use shared::Shared;
use stage::simulator::{ACCOUNT, Simulator, failure};
use stage::{Internet, refusal, request, settings, snapshot};
use support::{Clock, DUEL, Plugins, duel};

const HELLO: &str = "sample-parameter";
const UPTIME: &str = "sample-server";
const MASTER_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The shared database, the outside world, and the clock that every process sees.
struct Service {
    shared: Rc<Shared>,
    simulator: Rc<Simulator>,
    clock: Rc<Clock>,
}

impl Service {
    async fn start(battle: bool) -> Result<Self> {
        let clock = Clock::start();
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
        let settings_of = HostSettings {
            tenant: Some(organization.into()),
            ..HostSettings::new(MASTER_KEY)
        };
        Organization::open(&machine, settings_of, async |parts| {
            let external_id = || Ok("tenkacloud-fixture-external-id".to_owned());
            let connect = ConnectParts {
                external_id: &external_id,
                platform: Rc::clone(&parts.platform),
                transport: Rc::clone(&parts.transport),
                relays_pages: false,
                guests: self.simulator.guests(),
            };
            let hosting = CloudHosting::connect(&settings(), &connect).await?;
            let teams = Rc::clone(&parts.store);
            let stacks = hosting.engine(
                stack_offer(&[snapshot()], hosting.features())?.problems,
                Rc::new(move |job| teams.team(&job.team_id)),
            );
            let engine = CompetitionEngine::new(CompetitionParts {
                docker: Rc::new(NoContainers),
                offers_docker: false,
                cloud: Some(Rc::new(stacks)),
                clouds: None,
                applications: None,
                battles: vec![duel()],
                plugins: Rc::new(Plugins),
                submissions: Vec::new(),
                warnings: Vec::new(),
                left_out: Vec::new(),
            })?;
            Ok(Runtimes {
                engine: Rc::new(engine),
                public_probe: Rc::new(Internet::default()),
                account_connection: Some(hosting.account_connection()),
            })
        })
        .await
    }

    fn failures(&self) -> Vec<String> {
        self.clock.log.borrow().clone()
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
        let asked = service.clock.now();
        first.attend(asked + 60_000).await?;
        assert_eq!(game.status(&second).await?.0, "READY");
        // Both environments were ready together, and the event with them.
        assert!(service.clock.now() - asked < 1_000);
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
fn a_battle_that_starts_over_is_the_same_new_match_for_every_process() {
    hosting(async |service| {
        let (first, second) = (
            service.process("acme").await?,
            service.process("acme").await?,
        );
        let game = Game::create(&first, DUEL).await?;
        game.ask(&first, "POST", "/deploy", Value::Null).await?;
        first.attend(service.clock.now() + 60_000).await?;
        game.begin(&first).await?;
        service.later(10_000).await;
        let act = async |process: &Organization, run: Option<&Value>| {
            let mut body = json!({ "op": { "n": 1 } });
            if let Some(run) = run {
                body["runId"] = run.clone();
            }
            let path = "/portal/me/coordination/op";
            process
                .participant(game.portal(0, "POST", path, Some(body)))
                .await
        };
        let ended = act(&first, None).await?.body["projection"].clone();
        let over = format!("/problems/{DUEL}/coordination/reset");
        let started = game.ask(&second, "POST", &over, Value::Null).await?.body;
        assert_eq!(started["previousRunId"], "default");
        let current = &started["runId"];
        for process in [&first, &second] {
            let view = game.portal(0, "GET", "/portal/me", None);
            let view = process.participant(view).await?.body;
            assert_eq!(view["problems"][0]["coordinationRunId"], *current);
            let old = act(process, Some(&json!("default"))).await;
            assert_eq!(refusal(old).0, (409, "coordination_run_changed".into()));
        }
        let moved = act(&first, Some(current)).await?.body["projection"].clone();
        assert_ne!(moved["secret"], ended["secret"]);
        assert_eq!(moved["moves"].as_array().map(Vec::len), Some(1));
        // What the service cannot store is refused, and the match goes on without it.
        let body = json!({ "op": { "n": 2, "bulk": 3_000_000 } });
        let huge = game.portal(0, "POST", "/portal/me/coordination/op", Some(body));
        let huge = refusal(first.participant(huge).await).0;
        assert_eq!(huge, (507, "state_over_budget".into()));
        let score = second
            .run(|host| async { Ok(host.store.team(&game.teams[0].0)?.score.0) })
            .await?;
        assert_eq!(score, 1.0);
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

/// A time `minutes` from now, as a browser sends it.
fn from_now(service: &Service, minutes: i64) -> String {
    tenkacloud_core::js::iso(service.clock.now() + minutes * 60_000)
}

impl Game {
    async fn schedule(&self, process: &Organization, times: Value) -> Result<Value> {
        let answer = self.ask(process, "PATCH", "/schedule", times).await?;
        Ok(answer.body)
    }
    /// What the first team is told about playing.
    async fn gate(&self, process: &Organization) -> Result<String> {
        let view = self.portal(0, "GET", "/portal/me", None);
        let view = process.participant(view).await?.body;
        let held = self.detail(process).await?["heldStart"].is_object();
        assert_eq!(view["eventGate"]["held"] == true, held);
        Ok(view["eventGate"]["kind"].as_str().expect("gate").to_owned())
    }
    async fn detail(&self, process: &Organization) -> Result<Value> {
        Ok(self.ask(process, "GET", "", Value::Null).await?.body)
    }
}

/// As the schedule of the service does it: whoever is asked looks once a minute, if it is due.
async fn minutes_pass(service: &Service, process: &Organization, minutes: i64) -> Result<()> {
    for _ in 0..minutes {
        let until = service.clock.now() + 60_000;
        if waiting(&*service.shared, 10)
            .await?
            .contains(&"acme".to_owned())
        {
            process.attend(until).await?;
        }
        let rest = u64::try_from(until - service.clock.now()).unwrap_or(0);
        service.later(rest).await;
    }
    Ok(())
}

#[test]
fn an_event_is_deployed_started_ended_and_removed_at_its_times() {
    hosting(async |service| {
        let (first, second) = (
            service.process("acme").await?,
            service.process("acme").await?,
        );
        let game = Game::create(&first, HELLO).await?;
        service.simulator.take();
        let times = json!({
            "deployAt": from_now(&service, 10), "startsAt": from_now(&service, 20),
            "endsAt": from_now(&service, 30), "teardownAt": from_now(&service, 40),
            "timeZone": "Asia/Tokyo",
        });
        let answer = game.schedule(&first, times.clone()).await?;
        for key in ["deployAt", "startsAt", "endsAt", "teardownAt", "timeZone"] {
            assert_eq!(answer[key], times[key], "{key}");
        }
        // The deployment is postponed; its earlier time means nothing any more.
        let later = json!({ "deployAt": from_now(&service, 15) });
        game.schedule(&second, later).await?;
        minutes_pass(&service, &second, 14).await?;
        assert_eq!(service.stacks().0, 0);
        assert_eq!(game.status(&first).await?.0, "DRAFT");
        minutes_pass(&service, &first, 3).await?;
        assert_eq!(service.stacks().0, 2);
        assert_eq!(game.status(&second).await?.0, "READY");
        assert_eq!(game.gate(&second).await?, "scoring_not_started");
        minutes_pass(&service, &second, 4).await?;
        let detail = game.detail(&first).await?;
        assert_eq!(detail["heldStart"], Value::Null);
        assert_eq!(detail["status"], "READY");
        assert_eq!(game.gate(&second).await?, "ok");
        minutes_pass(&service, &first, 11).await?;
        assert_eq!(game.status(&second).await?.0, "ENDED");
        minutes_pass(&service, &second, 10).await?;
        assert_eq!(game.status(&first).await?.0, "TEARDOWN");
        assert_eq!(
            service.stacks(),
            (2, vec!["DELETE_COMPLETE".to_owned(); 2]),
            "nothing is deployed or removed twice"
        );
        let detail = game.detail(&first).await?;
        assert_eq!(detail["teardownStatus"], "complete");
        assert_eq!(detail["scheduleError"], Value::Null);
        minutes_pass(&service, &first, 1).await?;
        assert_eq!(waiting(&*service.shared, 10).await?, ["other"]);
        assert_eq!(service.failures(), Vec::<String>::new());
        Ok(())
    });
}

#[test]
fn an_event_that_is_not_ready_at_its_start_waits_for_its_organizer() {
    hosting(async |service| {
        let process = service.process("acme").await?;
        let game = Game::create(&process, HELLO).await?;
        let times = json!({
            "deployAt": from_now(&service, 1), "startsAt": from_now(&service, 10),
            "endsAt": from_now(&service, 30),
        });
        game.schedule(&process, times).await?;
        // One team's environment cannot be made.
        let created = Rc::new(std::cell::Cell::new(0));
        service.simulator.on(move |call| {
            let create = call.operation == "CreateStack";
            created.set(created.get() + usize::from(create));
            let refused = create && created.get() == 2;
            async move { refused.then(|| Ok(failure(400, "ValidationError", "No capacity."))) }
        });
        minutes_pass(&service, &process, 9).await?;
        let (status, mut states) = game.status(&process).await?;
        states.sort();
        assert_eq!(status, "DEPLOYING");
        assert_eq!(states, ["COMPLETE", "FAILED"]);
        let starts = game.detail(&process).await?["startsAt"].clone();
        assert!(starts.is_string());
        minutes_pass(&service, &process, 2).await?;
        // Nobody starts, not even the team that could.
        let detail = game.detail(&process).await?;
        assert_eq!(detail["heldStart"]["startsAt"], starts);
        assert_eq!(detail["startsAt"], Value::Null);
        assert_eq!(game.gate(&process).await?, "scoring_not_started");
        // The other team recovers, but time alone starts nothing any more, and ends nothing.
        service.simulator.heal();
        let retry = json!({ "retryFailedOnly": true });
        game.ask(&process, "POST", "/deploy", retry).await?;
        minutes_pass(&service, &process, 30).await?;
        assert_eq!(game.status(&process).await?.0, "READY");
        let detail = game.detail(&process).await?;
        assert_eq!(detail["heldStart"]["startsAt"], starts);
        assert_eq!(detail["startsAt"], Value::Null);
        assert_eq!(game.gate(&process).await?, "scoring_not_started");
        // The organizer chooses another time. The match stays as long as it was.
        let start = json!({ "startsAt": from_now(&service, 5) });
        let chosen = game.schedule(&process, start).await?;
        assert_eq!(chosen["endsAt"], from_now(&service, 25));
        assert_eq!(game.detail(&process).await?["heldStart"], Value::Null);
        minutes_pass(&service, &process, 4).await?;
        assert_eq!(game.gate(&process).await?, "scoring_not_started");
        minutes_pass(&service, &process, 2).await?;
        assert_eq!(game.gate(&process).await?, "ok");
        minutes_pass(&service, &process, 20).await?;
        assert_eq!(game.status(&process).await?.0, "ENDED");
        assert_eq!(service.failures(), Vec::<String>::new());
        Ok(())
    });
}

#[test]
fn an_order_in_which_nobody_could_play_is_refused() {
    hosting(async |service| {
        let process = service.process("acme").await?;
        let game = Game::create(&process, HELLO).await?;
        let at = |minutes| from_now(&service, minutes);
        for (times, kind) in [
            (json!({ "startsAt": at(-2) }), "past_starts_at"),
            (json!({ "endsAt": at(-2) }), "past_ends_at"),
            (json!({ "deployAt": at(-2) }), "past_deploy_at"),
            (json!({ "teardownAt": at(-2) }), "past_teardown_at"),
            (
                json!({ "endsAt": at(9), "teardownAt": at(8) }),
                "teardown_before_ends",
            ),
            (
                json!({ "endsAt": at(9), "deployAt": at(10) }),
                "deploy_after_ends",
            ),
            (
                json!({ "startsAt": at(9), "deployAt": at(10) }),
                "deploy_after_starts",
            ),
        ] {
            let ((status, refused), _) = refusal(game.schedule(&process, times).await);
            assert_eq!((status, refused.as_str()), (400, kind));
        }
        for body in [
            json!({ "timeZone": "Mars at noon" }),
            json!({ "deployAt": "tomorrow" }),
        ] {
            assert_eq!(refusal(game.schedule(&process, body).await).0.0, 400);
        }
        assert_eq!(refusal(game.begin(&process).await).0.0, 409);
        // What was accepted can be taken back.
        game.schedule(&process, json!({ "deployAt": at(5) }))
            .await?;
        let taken = game.schedule(&process, json!({ "deployAt": null })).await?;
        assert_eq!(taken["deployAt"], Value::Null);
        minutes_pass(&service, &process, 10).await?;
        assert_eq!(game.status(&process).await?.0, "DRAFT");
        // Deployed by hand, there is nothing left to schedule.
        game.ask(&process, "POST", "/deploy", Value::Null).await?;
        minutes_pass(&service, &process, 1).await?;
        let late = game.schedule(&process, json!({ "deployAt": at(5) })).await;
        assert_eq!(refusal(late).0, (409, "already_deployed".to_owned()));
        Ok(())
    });
}

#[test]
fn a_removal_that_was_refused_at_its_time_says_why_and_is_tried_again() {
    hosting(async |service| {
        let process = service.process("acme").await?;
        let game = Game::create(&process, HELLO).await?;
        // Creating the environments never ends by itself.
        service.simulator.on(move |call| {
            let created = call.operation == "CreateStack";
            async move {
                if created {
                    std::future::pending::<()>().await;
                }
                None
            }
        });
        game.ask(&process, "POST", "/deploy", Value::Null).await?;
        // Times can be chosen meanwhile.
        let removal = json!({ "teardownAt": from_now(&service, 2) });
        game.schedule(&process, removal).await?;
        minutes_pass(&service, &process, 4).await?;
        let refused = game.detail(&process).await?;
        assert_eq!(refused["status"], "DEPLOYING");
        assert_eq!(refused["scheduleError"]["operation"], "teardown");
        let message = refused["scheduleError"]["message"].as_str().expect("why");
        assert!(message.contains("being prepared"), "{message}");
        service.simulator.heal();
        minutes_pass(&service, &process, 5).await?;
        let removed = game.detail(&process).await?;
        assert_eq!(removed["status"], "TEARDOWN");
        assert_eq!(removed["teardownStatus"], "complete");
        assert_eq!(removed["scheduleError"], Value::Null);
        assert_eq!(service.stacks().1, ["DELETE_COMPLETE", "DELETE_COMPLETE"]);
        Ok(())
    });
}

#[test]
fn an_environment_that_could_not_be_removed_at_its_time_is_removed_later() {
    hosting(async |service| {
        let process = service.process("acme").await?;
        let game = Game::create(&process, HELLO).await?;
        game.ask(&process, "POST", "/deploy", Value::Null).await?;
        let removal = json!({ "teardownAt": from_now(&service, 5) });
        game.schedule(&process, removal).await?;
        minutes_pass(&service, &process, 4).await?;
        assert_eq!(game.detail(&process).await?["status"], "READY");
        service.simulator.fail("DeleteStack");
        minutes_pass(&service, &process, 6).await?;
        let failed = game.detail(&process).await?;
        assert_eq!(failed["status"], "TEARDOWN");
        let told = &failed["scheduleError"];
        assert_eq!(told["operation"], "teardown");
        let why = "2 of 2 environments could not be removed. Their deployments say why.";
        assert_eq!(told["message"], why);
        let made = service.simulator.made("DeleteStack").len();
        assert!((4..=20).contains(&made), "{made}");
        service.simulator.heal();
        minutes_pass(&service, &process, 5).await?;
        let removed = game.detail(&process).await?;
        assert_eq!(removed["teardownStatus"], "complete");
        assert_eq!(removed["scheduleError"], Value::Null);
        assert_eq!(service.stacks().1, ["DELETE_COMPLETE", "DELETE_COMPLETE"]);
        Ok(())
    });
}
