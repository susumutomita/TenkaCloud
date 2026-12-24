//! Several hosts of one organization on one shared database.

mod support;

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::{LocalBoxFuture, join_all};
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_replica::{Effects, Lease, Replica, Work, serve, waiting};
use tokio::task::{LocalSet, spawn_local, yield_now};

use support::{Lost, Shared};

fn prepare(database: Rc<dyn SqlDatabase>) -> Result<()> {
    database.exec(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE host_schema(version INTEGER NOT NULL) STRICT;
         INSERT INTO host_schema VALUES(5);
         CREATE TABLE host_events(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
         CREATE TABLE host_teams(id TEXT PRIMARY KEY,
           event_id TEXT NOT NULL REFERENCES host_events(id) ON DELETE CASCADE,
           score INTEGER NOT NULL, note TEXT) STRICT;",
    )
}

async fn shared() -> Result<Rc<Shared>> {
    Shared::with(&["acme", "other"]).await
}

struct Machine;

impl Platform for Machine {
    fn now(&self) -> i64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        i64::try_from(now.expect("time").as_millis()).expect("time")
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).expect("random bytes");
    }
    fn log(&self, _message: &str) {}
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

fn host(shared: &Rc<Shared>, organization: &str) -> Result<Work> {
    let remote = Rc::clone(shared) as _;
    let replica = Replica::new(remote, Rc::new(Machine), organization, prepare)?;
    Ok(Work {
        replica: Rc::new(replica),
        effects: Rc::new(Effects::default()),
        lease: None,
        start: Rc::new(|task| {
            spawn_local(task);
        }),
    })
}

type Section<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

fn write(work: &Work, sql: &str, values: &[SqlValue]) -> Result<()> {
    work.replica.database().query(sql, values).map(drop)
}

/// One request that only runs a statement.
async fn exec(work: &Work, sql: &str) -> Result<()> {
    let run = || -> Section<'_, Result<()>> { Box::pin(async { write(work, sql, &[]) }) };
    serve(work, run).await?
}

async fn read(work: &Work, sql: &str) -> Result<Vec<Row>> {
    let run = || -> Section<'_, Result<Vec<Row>>> {
        Box::pin(async { work.replica.database().query(sql, &[]) })
    };
    serve(work, run).await?
}

async fn score(work: &Work) -> Result<i64> {
    integer(
        &read(work, "SELECT score FROM host_teams WHERE id='a'").await?[0],
        0,
    )
}

fn run(test: impl AsyncFnOnce() -> Result<()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let result = LocalSet::new().block_on(&runtime.expect("runtime"), test());
    result.expect("test");
}

const SETUP: &str = "INSERT INTO host_events VALUES('e','{}'); INSERT INTO host_teams VALUES('a','e',0,NULL),('b','e',0,'x')";

async fn prepared(shared: &Rc<Shared>) -> Result<Work> {
    let work = host(shared, "acme")?;
    for statement in SETUP.split("; ") {
        exec(&work, statement).await?;
    }
    Ok(work)
}

#[test]
fn another_host_sees_every_committed_row_and_no_other_organization() {
    run(async || {
        let shared = shared().await?;
        let first = prepared(&shared).await?;
        let second = host(&shared, "acme")?;
        let teams = "SELECT id,event_id,score,note FROM host_teams ORDER BY rowid";
        assert_eq!(read(&second, teams).await?, read(&first, teams).await?);
        exec(
            &second,
            "UPDATE host_teams SET score=7, note=NULL WHERE id='b'",
        )
        .await?;
        exec(&second, "DELETE FROM host_teams WHERE id='a'").await?;
        let rows = read(&first, teams).await?;
        assert_eq!(
            (rows.len(), text(&rows[0], 0)?, integer(&rows[0], 2)?),
            (1, "b", 7)
        );
        assert_eq!(rows[0][3], SqlValue::Null);
        exec(&first, "DELETE FROM host_events WHERE id='e'").await?;
        assert!(read(&second, teams).await?.is_empty());
        assert!(read(&host(&shared, "acme")?, teams).await?.is_empty());
        let other = host(&shared, "other")?;
        assert!(read(&other, "SELECT * FROM host_events").await?.is_empty());
        let unknown = read(&host(&shared, "nobody")?, teams).await;
        assert!(unknown.is_err_and(|error| error.to_string() == "Unknown organization."));
        Ok(())
    });
}

#[test]
fn concurrent_requests_of_several_hosts_lose_no_update() {
    run(async || {
        let shared = shared().await?;
        prepared(&shared).await?;
        let hosts = [
            host(&shared, "acme")?,
            host(&shared, "acme")?,
            host(&shared, "acme")?,
        ];
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        let requests = (0..30).map(|index| exec(&hosts[index % 3], raise));
        let done = join_all(requests).await;
        let accepted = done.iter().filter(|result| result.is_ok()).count();
        assert_eq!(score(&hosts[0]).await?, accepted as i64);
        assert!(accepted >= 25, "{accepted}");
        // One process orders its own requests, so they never compete with each other.
        let requests = (0..30).map(|_| exec(&hosts[1], raise));
        assert!(join_all(requests).await.iter().all(Result::is_ok));
        assert_eq!(score(&hosts[2]).await?, accepted as i64 + 30);
        Ok(())
    });
}

#[test]
fn a_lost_answer_is_neither_repeated_nor_forgotten() {
    run(async || {
        let shared = shared().await?;
        let work = prepared(&shared).await?;
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        for lost in [Lost::Answer, Lost::Request] {
            shared.lose.borrow_mut().push(lost);
            exec(&work, raise).await?;
        }
        assert_eq!(score(&host(&shared, "acme")?).await?, 2);
        *shared.lose.borrow_mut() = vec![Lost::Request; 3];
        let failed = exec(&work, raise).await.expect_err("unknown");
        assert_eq!(failed.to_string(), "The database did not answer. Retry.");
        assert_eq!(score(&work).await?, 2);
        *shared.lose.borrow_mut() = vec![Lost::Request, Lost::Request, Lost::Answer];
        assert!(exec(&work, raise).await.is_err());
        assert_eq!(score(&work).await?, 3);
        Ok(())
    });
}

/// A deployment: records the intent, asks the outside world, records the answer.
fn deployment<'a>(work: &'a Work, outside: &'a Cell<usize>) -> Section<'a, Result<()>> {
    Box::pin(async {
        write(work, "UPDATE host_teams SET note='asked' WHERE id='a'", &[])?;
        work.effects.settled().await;
        outside.set(outside.get() + 1);
        for _ in 0..20 {
            yield_now().await;
        }
        write(
            work,
            "UPDATE host_teams SET note='answered' WHERE id='a'",
            &[],
        )?;
        write(
            work,
            "INSERT INTO host_teams VALUES('mine','e',1,NULL)",
            &[],
        )
    })
}

#[test]
fn an_intent_is_durable_before_its_effect_and_later_sections_move_on() {
    run(async || {
        let shared = shared().await?;
        let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
        let outside = Cell::new(0);
        let watch = async {
            while outside.get() == 0 {
                yield_now().await;
            }
            let asked = read(&second, "SELECT note FROM host_teams WHERE id='a'").await?;
            assert_eq!(text(&asked[0], 0)?, "asked");
            // Takes the same free place as the row that the deployment adds.
            exec(&second, "INSERT INTO host_teams VALUES('other','e',2,NULL)").await?;
            // Changes another column of the row that the deployment is about to change.
            exec(&second, "UPDATE host_teams SET score=5 WHERE id='a'").await
        };
        let deploy = serve(&first, || deployment(&first, &outside));
        let (deployed, watched) = futures_util::join!(deploy, watch);
        deployed??;
        watched?;
        assert_eq!(outside.get(), 1);
        let rows = read(&second, "SELECT id FROM host_teams ORDER BY id").await?;
        let names = rows
            .iter()
            .map(|row| text(row, 0))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(names, ["a", "b", "mine", "other"]);
        let both = "SELECT id FROM host_teams WHERE note='answered' AND score=5";
        assert_eq!(read(&second, both).await?.len(), 1);
        Ok(())
    });
}

#[test]
fn a_later_section_never_overwrites_what_others_changed() {
    run(async || {
        for (interference, overwritten) in [
            ("DELETE FROM host_events WHERE id='e'", "note='answered'"),
            (
                "INSERT INTO host_teams VALUES('mine','e',2,NULL)",
                "score=1",
            ),
        ] {
            let shared = shared().await?;
            let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
            let outside = Cell::new(0);
            let interfere = async {
                while outside.get() == 0 {
                    yield_now().await;
                }
                exec(&second, interference).await
            };
            let deploy = serve(&first, || deployment(&first, &outside));
            let (deployed, interfered) = futures_util::join!(deploy, interfere);
            interfered?;
            let refused = deployed.and_then(|result| result);
            assert!(refused.is_err(), "{interference}");
            let overwritten = format!("SELECT * FROM host_teams WHERE {overwritten}");
            assert!(
                read(&second, &overwritten).await?.is_empty(),
                "{interference}"
            );
        }
        Ok(())
    });
}

#[test]
fn a_task_starts_once_and_only_after_its_section() {
    run(async || {
        let shared = shared().await?;
        let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
        let started = Rc::new(Cell::new(0));
        let accept = |work: &Work| -> Section<'static, Result<()>> {
            let (work, started) = (work.clone(), Rc::clone(&started));
            Box::pin(async move {
                write(
                    &work,
                    "UPDATE host_teams SET score=score+1 WHERE id='a'",
                    &[],
                )?;
                let task: LocalBoxFuture<'static, ()> = Box::pin({
                    let work = work.clone();
                    async move {
                        started.set(started.get() + 1);
                        let note = "UPDATE host_teams SET note='ran' WHERE id='b'";
                        write(&work, note, &[]).expect("note");
                    }
                });
                work.effects.spawn(task);
                Ok(())
            })
        };
        // Both compute on the same rows; one of them starts over.
        let both = futures_util::join!(
            serve(&first, || accept(&first)),
            serve(&second, || accept(&second))
        );
        both.0??;
        both.1??;
        assert_eq!(score(&first).await?, 2);
        for _ in 0..200 {
            yield_now().await;
        }
        assert_eq!(started.get(), 2);
        assert_eq!(
            text(
                &read(&second, "SELECT note FROM host_teams WHERE id='b'").await?[0],
                0
            )?,
            "ran"
        );
        // Reading costs one request.
        let before = shared.batches.get();
        score(&first).await?;
        assert_eq!(shared.batches.get() - before, 1);
        Ok(())
    });
}

/// Lets the lease of `organization` run out, as 30 seconds would.
fn expire(shared: &Shared, organization: &str) -> Result<()> {
    let expire = "UPDATE tenkacloud_organizations SET held_until=0 WHERE id=?";
    let expired = shared.database.query(expire, params![organization]);
    expired.map(drop)
}

#[test]
fn one_process_at_a_time_does_the_unfinished_work() {
    run(async || {
        let shared = shared().await?;
        let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
        let waits = async || {
            let mut names = waiting(&*shared, 10).await?;
            names.sort();
            Ok::<_, Fault>(names)
        };
        assert_eq!(waits().await?, ["acme", "other"]);
        let Some(lease) = Lease::acquire(&first.replica, "one").await? else {
            panic!("the lease is free");
        };
        assert!(Lease::acquire(&second.replica, "two").await?.is_none());
        assert!(lease.renew(&first.replica).await?);
        assert_eq!(waits().await?, ["other"]);
        // Others still serve requests.
        exec(&second, "UPDATE host_teams SET score=1 WHERE id='a'").await?;
        // A look that knew everything decides when the next one is; anything newer wants one now.
        lease.release(&first.replica, None).await?;
        assert_eq!(waits().await?, ["acme", "other"]);
        let lease = Lease::acquire(&first.replica, "three").await?;
        first.replica.pull().await?;
        lease.expect("free").release(&first.replica, None).await?;
        assert_eq!(waits().await?, ["other"]);
        exec(&second, "UPDATE host_teams SET score=2 WHERE id='a'").await?;
        assert_eq!(waits().await?, ["acme", "other"]);
        Ok(())
    });
}

#[test]
fn work_whose_lease_was_taken_over_changes_nothing_more() {
    run(async || {
        let shared = shared().await?;
        let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
        let lease = Lease::acquire(&first.replica, "one").await?;
        let outside = Cell::new(0);
        let working = Work {
            lease: lease.map(Rc::new),
            ..first.clone()
        };
        let take_over = async {
            while outside.get() == 0 {
                yield_now().await;
            }
            expire(&shared, "acme")?;
            Lease::acquire(&second.replica, "two").await
        };
        let deploy = serve(&working, || deployment(&working, &outside));
        let (deployed, taken) = futures_util::join!(deploy, take_over);
        assert!(taken?.is_some());
        assert!(deployed.is_err_and(|error| error.to_string().starts_with("Another operation")));
        let note = "SELECT note FROM host_teams WHERE id='a'";
        assert_eq!(text(&read(&second, note).await?[0], 0)?, "asked");
        // Work without a lease is a request, which nobody has to hand over.
        exec(&first, "UPDATE host_teams SET score=3 WHERE id='a'").await
    });
}
