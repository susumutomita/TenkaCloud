//! Several hosts of one organization on one shared database.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::{LocalBoxFuture, join_all};
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::Result;
use tenkacloud_replica::{
    Effects, Remote, RemoteFault, Replica, Statement, Work, create_organization, serve,
};
use tenkacloud_sqlite::LocalDatabase;
use tokio::task::{LocalSet, spawn_local, yield_now};

/// The shared database. Every batch takes a while, and the next one can lose its answer.
struct Shared {
    database: LocalDatabase,
    batches: Cell<usize>,
    lose: RefCell<Vec<Lost>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Lost {
    Request,
    Answer,
}

#[async_trait(?Send)]
impl Remote for Shared {
    async fn batch(&self, statements: Vec<Statement>) -> Result<Vec<Vec<Row>>, RemoteFault> {
        yield_now().await;
        self.batches.set(self.batches.get() + 1);
        let writes = statements.iter().any(|each| each.sql.starts_with("UPDATE"));
        let lost = if writes {
            self.lose.borrow_mut().pop()
        } else {
            None
        };
        if lost == Some(Lost::Request) {
            return Err(RemoteFault::Unknown("lost".into()));
        }
        let refused = |error: &dyn std::fmt::Display| RemoteFault::Refused(error.to_string());
        self.database
            .exec("BEGIN")
            .map_err(|error| refused(&error))?;
        let answers = statements
            .iter()
            .map(|each| self.database.query(&each.sql, &each.values))
            .collect::<Result<Vec<_>>>();
        let end = if answers.is_ok() {
            "COMMIT"
        } else {
            "ROLLBACK"
        };
        self.database.exec(end).map_err(|error| refused(&error))?;
        yield_now().await;
        if lost == Some(Lost::Answer) {
            return Err(RemoteFault::Unknown("lost".into()));
        }
        answers.map_err(|error| refused(&error))
    }
}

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
    let shared = Rc::new(Shared {
        database: LocalDatabase::memory()?,
        batches: Cell::new(0),
        lose: RefCell::default(),
    });
    for organization in ["acme", "other"] {
        create_organization(&*shared, organization).await?;
    }
    Ok(shared)
}

fn host(shared: &Rc<Shared>, organization: &str) -> Result<Work> {
    let counter = Cell::new(0_u8);
    let identity = SEQUENCE.with(|sequence| sequence.replace(sequence.get() + 1));
    Ok(Work {
        replica: Rc::new(Replica::new(Rc::clone(shared) as _, organization, prepare)?),
        effects: Rc::new(Effects::default()),
        exclusive: &["host_teams"],
        random: Rc::new(move || {
            counter.set(counter.get().wrapping_add(1));
            let mut bytes = [identity; 16];
            bytes[0] = counter.get();
            bytes
        }),
        start: Rc::new(|task| {
            spawn_local(task);
        }),
    })
}

thread_local! {
    static SEQUENCE: Cell<u8> = const { Cell::new(0) };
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
    let runtime = tokio::runtime::Builder::new_current_thread().build();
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
        assert!(accepted >= 20, "{accepted}");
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
            exec(&second, "UPDATE host_teams SET score=5 WHERE id='b'").await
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
        Ok(())
    });
}

#[test]
fn a_later_section_never_overwrites_what_others_changed() {
    run(async || {
        for (interference, overwritten) in [
            (
                "UPDATE host_teams SET score=9 WHERE id='a'",
                "note='answered'",
            ),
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
        // Reading costs one request, however many ask at once.
        let before = shared.batches.get();
        join_all((0..50).map(|_| score(&first))).await;
        assert!(shared.batches.get() - before <= 2);
        Ok(())
    });
}
