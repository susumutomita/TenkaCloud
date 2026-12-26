//! Several hosts of one organization on one shared database.

mod support;

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::Poll;
use std::time::Duration;

use futures_util::future::{LocalBoxFuture, join_all};
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_replica::{
    Archive, Effects, Lease, Replica, SWEEP, State, Work, close, create_organization,
    delete_organization, operations, reopen, restore, serve, state, waiting,
};
use tokio::task::{LocalSet, spawn_local, yield_now};
use tokio::time::Instant;

use support::{Lost, Shared};

fn prepare(database: Rc<dyn SqlDatabase>) -> Result<()> {
    database.exec(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE host_schema(version INTEGER NOT NULL) STRICT;
         INSERT INTO host_schema VALUES(5);
         CREATE TABLE host_events(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
         CREATE TABLE host_teams(id TEXT PRIMARY KEY,
           event_id TEXT NOT NULL REFERENCES host_events(id) ON DELETE CASCADE,
           score INTEGER NOT NULL, note TEXT) STRICT;
         CREATE TABLE host_audit(id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;",
    )
}

async fn shared() -> Result<Rc<Shared>> {
    Shared::with(&["acme", "other"]).await
}

thread_local! {
    /// When the test began.
    static BEGAN: Instant = Instant::now();
    /// By how many milliseconds the clock of these hosts is ahead.
    static AHEAD: Cell<i64> = const { Cell::new(0) };
}

struct Machine;

impl Platform for Machine {
    fn now(&self) -> i64 {
        let since = BEGAN.with(Instant::elapsed).as_millis();
        1_800_000_000_000 + i64::try_from(since).expect("time") + AHEAD.get()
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
    serve(work, false, run).await?
}

async fn read(work: &Work, sql: &str) -> Result<Vec<Row>> {
    let run = || -> Section<'_, Result<Vec<Row>>> {
        Box::pin(async { work.replica.database().query(sql, &[]) })
    };
    serve(work, false, run).await?
}

async fn score(work: &Work) -> Result<i64> {
    integer(
        &read(work, "SELECT score FROM host_teams WHERE id='a'").await?[0],
        0,
    )
}

fn run(test: impl AsyncFnOnce() -> Result<()>) {
    run_with_clock(false, test);
}

/// Time only passes while everybody waits, so a busy machine changes nothing.
fn run_undisturbed(test: impl AsyncFnOnce() -> Result<()>) {
    run_with_clock(true, test);
}

fn run_with_clock(paused: bool, test: impl AsyncFnOnce() -> Result<()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(paused)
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
fn a_table_that_is_emptied_at_once_is_empty_for_everybody() {
    run(async || {
        let shared = shared().await?;
        let (first, second) = (prepared(&shared).await?, host(&shared, "acme")?);
        let count = "SELECT count(*) FROM host_teams";
        assert_eq!(integer(&read(&second, count).await?[0], 0)?, 2);
        exec(&first, "DELETE FROM host_teams").await?;
        for work in [&first, &second, &host(&shared, "acme")?] {
            assert_eq!(integer(&read(work, count).await?[0], 0)?, 0);
        }
        Ok(())
    });
}

#[test]
fn concurrent_requests_of_several_hosts_lose_no_update() {
    run_undisturbed(async || {
        let shared = shared().await?;
        prepared(&shared).await?;
        let hosts = (0..20).map(|_| host(&shared, "acme"));
        let hosts = hosts.collect::<Result<Vec<_>>>()?;
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        let requests = (0..30).map(|index| exec(&hosts[index % 20], raise));
        // However many they are, one of them gets on each time.
        assert!(join_all(requests).await.iter().all(Result::is_ok));
        assert_eq!(score(&hosts[0]).await?, 30);
        // One process orders its own requests, so they never compete with each other.
        let before = shared.batches.get();
        let requests = (0..30).map(|_| exec(&hosts[1], raise));
        assert!(join_all(requests).await.iter().all(Result::is_ok));
        // Each asked for the latest rows, and few commits were enough for all of them.
        assert!(shared.batches.get() - before <= 30 + 4);
        assert_eq!(score(&hosts[2]).await?, 30 + 30);
        Ok(())
    });
}

#[test]
fn who_comes_too_late_hears_with_the_refusal_what_came_first() {
    run_undisturbed(async || {
        let shared = shared().await?;
        let hosts = [prepared(&shared).await?, host(&shared, "acme")?];
        assert_eq!(score(&hosts[1]).await?, 0);
        let before = shared.batches.get();
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        for done in join_all(hosts.iter().map(|host| exec(host, raise))).await {
            done?;
        }
        // Both asked for the latest rows and committed. The one that was refused committed again.
        assert_eq!(shared.batches.get() - before, 2 + 2 + 1);
        assert_eq!(score(&hosts[0]).await?, 2);
        assert_eq!(score(&hosts[1]).await?, 2);
        Ok(())
    });
}

#[test]
fn who_was_refused_commits_together_with_those_who_waited_meanwhile() {
    run_undisturbed(async || {
        let shared = shared().await?;
        let (many, one) = (prepared(&shared).await?, host(&shared, "acme")?);
        assert_eq!(score(&one).await?, 0);
        let before = shared.batches.get();
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        let requests = [&one, &many, &many, &many, &many].map(|host| exec(host, raise));
        for done in join_all(requests).await {
            done?;
        }
        // Each asked for the latest rows. Of the first two commits one was refused, and the next
        // one was for all that were left.
        assert_eq!(shared.batches.get() - before, 5 + 2 + 1);
        // Nor does a refused group fall apart.
        let before = shared.batches.get();
        let requests =
            [&many, &one, &many, &many, &many, &many, &one, &one].map(|host| exec(host, raise));
        for done in join_all(requests).await {
            done?;
        }
        // One alone from each host, then both groups at once, then the one that was refused.
        assert_eq!(shared.batches.get() - before, 8 + 2 + 2 + 1);
        assert_eq!(score(&many).await?, 13);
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
        let kind = failed.host_error().map(|refusal| &*refusal.kind);
        assert_eq!(kind, Some("outcome_unknown"));
        assert_eq!(score(&work).await?, 2);
        *shared.lose.borrow_mut() = vec![Lost::Request, Lost::Request, Lost::Answer];
        assert!(exec(&work, raise).await.is_err());
        assert_eq!(score(&work).await?, 3);
        Ok(())
    });
}

/// A deployment: records the intent, asks the outside world, records the answer.
#[test]
fn a_commit_that_others_followed_is_not_made_again() {
    run(async || {
        let shared = shared().await?;
        let work = prepared(&shared).await?;
        let before = score(&work).await?;
        shared.lose.borrow_mut().push(Lost::Overtaken(3));
        exec(&work, "UPDATE host_teams SET score=score+1 WHERE id='a'").await?;
        assert_eq!(score(&work).await?, before + 1);
        // After too many others nobody can tell any more, and then nobody claims to.
        shared.lose.borrow_mut().push(Lost::Overtaken(1_000));
        let unknown = exec(&work, "UPDATE host_teams SET score=score+1 WHERE id='a'").await;
        let unknown = unknown.expect_err("unknown");
        let refusal = unknown.host_error().expect("refusal");
        assert_eq!((refusal.status, &*refusal.kind), (503, "outcome_unknown"));
        assert_eq!(score(&work).await?, before + 2);
        Ok(())
    });
}

#[test]
fn requests_that_become_durable_together_see_each_other_and_fail_alone() {
    run_undisturbed(async || {
        let shared = shared().await?;
        let work = prepared(&shared).await?;
        let add = |id: &'static str| {
            let work = &work;
            async move {
                let insert =
                    "INSERT INTO host_teams VALUES(?,'e',(SELECT count(*) FROM host_teams),NULL)";
                let write = || -> Section<'_, Result<()>> {
                    Box::pin(async move { write(work, insert, params![id]) })
                };
                serve(work, false, write).await?
            }
        };
        let done = join_all(["c", "d", "d", "f", "g"].map(add)).await;
        assert_eq!(done.iter().filter(|done| done.is_err()).count(), 1);
        let scores = "SELECT id,score FROM host_teams ORDER BY rowid";
        let rows = read(&host(&shared, "acme")?, scores).await?;
        let rows = rows.iter().skip(2);
        let rows: Vec<_> = rows
            .map(|row| Ok((text(row, 0)?, integer(row, 1)?)))
            .collect::<Result<_>>()?;
        assert_eq!(rows, [("c", 2), ("d", 3), ("f", 4), ("g", 5)]);
        Ok(())
    });
}

#[test]
fn a_group_whose_first_member_vanishes_is_finished_by_the_others() {
    run_undisturbed(async || {
        let shared = shared().await?;
        let work = prepared(&shared).await?;
        let raise = "UPDATE host_teams SET score=score+1 WHERE id='a'";
        // Its commit either reached the database or not. Nobody can tell from here.
        for lost in [None, Some(Lost::Request)] {
            let score_before = score(&work).await?;
            let before = shared.batches.get();
            let mut requests: Vec<_> = (0..4).map(|_| Box::pin(exec(&work, raise))).collect();
            let mut done = [false; 4];
            let mut vanished = None;
            while done.iter().filter(|done| **done).count() < 3 {
                for (index, request) in requests.iter_mut().enumerate() {
                    if done[index] || vanished == Some(index) {
                        continue;
                    }
                    let sent = shared.batches.get() - before;
                    if let Poll::Ready(ended) = futures_util::poll!(request.as_mut()) {
                        ended?;
                        done[index] = true;
                    }
                    // Four ask for the latest rows, one commits alone, and the next for the rest.
                    match (sent, shared.batches.get() - before) {
                        (4, 5) => shared.lose.borrow_mut().extend(lost),
                        (5, 6) => {
                            vanished = Some(index);
                            AHEAD.set(AHEAD.get() + 10_000);
                        }
                        _ => {}
                    }
                }
                Machine.sleep(1).await;
            }
            assert!(vanished.is_some());
            assert_eq!(score(&work).await?, score_before + 4);
        }
        Ok(())
    });
}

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
        let deploy = serve(&first, false, || deployment(&first, &outside));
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
fn nobody_loses_an_entry_of_the_history_or_fails_because_of_one() {
    run(async || {
        let shared = shared().await?;
        let hosts = [prepared(&shared).await?, host(&shared, "acme")?];
        exec(&hosts[0], "INSERT INTO host_audit VALUES(1,'[{\"n\":-1}]')").await?;
        // The whole room asks the cloud for access at once, and each answer is written down.
        let asked = tokio::sync::Barrier::new(20);
        let ask = |n: usize| {
            let (work, asked) = (&hosts[n % 2], &asked);
            serve(work, false, move || -> Section<'_, Result<()>> {
                Box::pin(async move {
                    write(work, "UPDATE host_teams SET note='asked' WHERE id='a'", &[])?;
                    work.effects.settled().await;
                    asked.wait().await;
                    // Every fourth finds the row full, and begins the next one.
                    let row = if n.is_multiple_of(4) { 2 } else { 1 };
                    let begin = "INSERT INTO host_audit VALUES(?,'[]') ON CONFLICT DO NOTHING";
                    write(work, begin, params![row])?;
                    let add = "UPDATE host_audit SET body=json_insert(body,'$[#]',json_object('n',?)) WHERE id=?";
                    write(work, add, params![n as i64, row])
                })
            })
        };
        for answer in futures_util::future::join_all((0..20).map(ask)).await {
            answer??;
        }
        for (id, count) in [(1, 16), (2, 5)] {
            let entries = format!(
                "SELECT DISTINCT value FROM host_audit, json_each(body) WHERE host_audit.id={id}"
            );
            assert_eq!(read(&hosts[1], &entries).await?.len(), count);
        }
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
            let deploy = serve(&first, false, || deployment(&first, &outside));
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
            serve(&first, false, || accept(&first)),
            serve(&second, false, || accept(&second))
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
        let deploy = serve(&working, false, || deployment(&working, &outside));
        let (deployed, taken) = futures_util::join!(deploy, take_over);
        assert!(taken?.is_some());
        assert!(deployed.is_err_and(|error| error.to_string().starts_with("Another operation")));
        let note = "SELECT note FROM host_teams WHERE id='a'";
        assert_eq!(text(&read(&second, note).await?[0], 0)?, "asked");
        // Work without a lease is a request, which nobody has to hand over.
        exec(&first, "UPDATE host_teams SET score=3 WHERE id='a'").await
    });
}

const TEAMS: &str = "SELECT id,event_id,score,note FROM host_teams ORDER BY rowid";

fn refused<T>(result: Result<T>, kind: &str) -> bool {
    result.is_err_and(|fault| fault.host_error().is_some_and(|error| error.kind == kind))
}

#[test]
fn an_organization_moves_to_another_database_and_is_never_served_in_both() {
    run(async || {
        let shared = shared().await?;
        let first = prepared(&shared).await?;
        // A definition is known by the digest of its text, line breaks and all.
        let text = "UPDATE host_events SET body='{\n  \"line\": \"a\\nb\"\r\n}' WHERE id='e'";
        exec(&first, text).await?;
        let stored = read(&first, "SELECT * FROM host_events").await?;
        let teams = read(&first, TEAMS).await?;

        let working = Lease::acquire(&first.replica, "one").await?.expect("free");
        let other = host(&shared, "acme")?;
        let mine = Lease::acquire(&other.replica, "two").await?;
        assert!(mine.is_none(), "somebody is in the middle of something");
        assert!(close(&other.replica, &working).await?);
        let asked = "UPDATE host_teams SET score=9 WHERE id='a'";
        for work in [&first, &other, &host(&shared, "acme")?] {
            assert!(refused(exec(work, asked).await, "organization_closed"));
            assert!(!working.renew(&work.replica).await?);
        }
        assert_eq!(waiting(&*shared, 10).await?, ["other"]);

        let archive = host(&shared, "acme")?.replica.export("mark").await?;
        let written = archive.to_text()?;
        let read_back = Archive::parse(&written)?;
        assert_eq!(
            (read_back.organization(), read_back.service()),
            ("acme", "mark")
        );
        assert!(read_back.closed());
        assert_eq!(
            (read_back.len(), read_back.to_text()?),
            (3, written.clone())
        );
        for broken in [
            "",
            &written[..written.len() - 5],
            &written.replacen("\"b\"", "\"c\"", 1),
        ] {
            assert!(Archive::parse(broken).is_err());
        }

        let elsewhere = Shared::with(&["other"]).await?;
        restore(&*elsewhere, &read_back, "attempt").await?;
        let moved = host(&elsewhere, "acme")?;
        assert_eq!(read(&moved, "SELECT * FROM host_events").await?, stored);
        assert_eq!(read(&moved, TEAMS).await?, teams);
        exec(&moved, asked).await?;
        assert!(restore(&*elsewhere, &read_back, "again").await.is_err());
        assert!(
            !delete_organization(&*elsewhere, "acme").await?,
            "it is served"
        );
        assert_eq!(score(&moved).await?, 9);

        // Without the other one, it goes on where it was.
        assert!(reopen(&*shared, "acme").await?);
        assert!(!reopen(&*shared, "acme").await?);
        exec(&first, "UPDATE host_teams SET score=1 WHERE id='a'").await?;
        assert_eq!(score(&other).await?, 1);
        Ok(())
    });
}

#[test]
fn a_restored_organization_is_what_was_exported_for_whoever_knew_the_deleted_one() {
    run(async || {
        let shared = shared().await?;
        let first = prepared(&shared).await?;
        let archive = first.replica.export("mark").await?;
        assert!(!archive.closed());
        exec(&first, "INSERT INTO host_teams VALUES('later','e',3,NULL)").await?;
        exec(&first, "UPDATE host_teams SET score=5 WHERE id='a'").await?;
        let lease = Lease::acquire(&first.replica, "one").await?.expect("free");
        assert!(close(&first.replica, &lease).await?);
        assert!(delete_organization(&*shared, "acme").await?);
        assert_eq!(state(&*shared, "acme").await?, None);
        let rows = "SELECT 1 FROM tenkacloud_rows WHERE organization='acme'";
        assert!(shared.database.query(rows, &[])?.is_empty());
        assert!(
            !create_organization(&*shared, "acme").await?,
            "a stranger gets the name"
        );

        // One attempt that did not end is no organization, and does not hinder the next one.
        shared.lose.borrow_mut().push(Lost::Request);
        assert!(restore(&*shared, &archive, "one").await.is_err());
        restore(&*shared, &archive, "two").await?;
        assert_eq!(state(&*shared, "acme").await?, Some(State::Open));
        for work in [&first, &host(&shared, "acme")?] {
            assert_eq!(read(work, TEAMS).await?.len(), 2);
            assert_eq!(score(work).await?, 0);
        }
        exec(&first, "UPDATE host_teams SET score=2 WHERE id='a'").await?;
        assert_eq!(score(&host(&shared, "acme")?).await?, 2);
        let done = operations(&*shared).await?;
        let done = done
            .iter()
            .map(|(_, name, operation)| (&**name, &**operation));
        assert_eq!(
            done.collect::<Vec<_>>(),
            [("acme", "restored"), ("acme", "deleted")]
        );
        Ok(())
    });
}

#[test]
fn deleted_rows_are_forgotten_once_they_are_many() {
    run(async || {
        let shared = shared().await?;
        let work = prepared(&shared).await?;
        let (late, early) = (host(&shared, "acme")?, host(&shared, "acme")?);
        let count = "SELECT count(*) FROM host_events";
        let before = integer(&read(&early, count).await?[0], 0)?;
        let many = format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{SWEEP})
             INSERT INTO host_events SELECT 'passing '||i, '{{}}' FROM n"
        );
        exec(&work, &many).await?;
        assert_eq!(read(&late, count).await?.len(), 1);
        exec(&work, "DELETE FROM host_events WHERE id LIKE 'passing %'").await?;

        let left =
            "SELECT count(*) FROM tenkacloud_rows WHERE organization='acme' AND body IS NULL";
        let left = || integer(&shared.database.query(left, &[])?[0], 0);
        assert_eq!(left()?, i64::try_from(SWEEP).expect("number"));
        // Only who saw them go does that, and nobody who still knew them is misled.
        early.replica.sweep().await?;
        assert_eq!(left()?, i64::try_from(SWEEP).expect("number"));
        work.replica.sweep().await?;
        assert_eq!(left()?, 0);
        for host in [&late, &early, &work] {
            assert_eq!(integer(&read(host, count).await?[0], 0)?, before);
            assert_eq!(score(host).await?, score(&work).await?);
        }
        exec(&late, "UPDATE host_teams SET score=score+1").await?;
        assert_eq!(score(&early).await?, score(&late).await?);
        Ok(())
    });
}
