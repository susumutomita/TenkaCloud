//! What the replica relies on, whichever database answers.

use std::rc::Rc;
use std::time::Duration;

use futures_util::future::{LocalBoxFuture, join_all};
use tenkacloud_core::db::{SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_replica::{
    Archive, Effects, Lease, Remote, RemoteFault, Replica, Statement, Work, close,
    create_organization, delete_organization, record_offer, recorded_offer, restore, serve,
};

struct Machine;

impl Platform for Machine {
    fn now(&self) -> i64 {
        0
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

fn host(remote: Rc<dyn Remote>) -> Result<Work> {
    let replica = Replica::new(remote, Rc::new(Machine), "acme", |database| {
        database.exec("CREATE TABLE host_notes(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT")
    })?;
    Ok(Work {
        replica: Rc::new(replica),
        effects: Rc::new(Effects::default()),
        lease: None,
        start: Rc::new(|_| panic!("nothing to start")),
    })
}

async fn run(work: &Work, sql: &str, values: &[SqlValue]) -> Result<Vec<Vec<SqlValue>>> {
    let make = || -> LocalBoxFuture<'_, _> {
        Box::pin(async { work.replica.database().query(sql, values) })
    };
    serve(work, false, make).await?
}

const COUNT: &str = "SELECT count(*),sum(length(body)) FROM host_notes";

pub async fn contract(connect: impl Fn() -> Result<Rc<dyn Remote>>) -> Result<()> {
    let remote = connect()?;
    let ask = async |sql: &str, values: &[SqlValue]| {
        remote.batch(vec![Statement::new(sql, values)]).await
    };
    let odd = "引用 \" ' \\ \n \u{1f600}";
    // The largest integers are only ever written and compared.
    let same = "SELECT ?=-9223372036854775807-1, ?=9223372036854775807, ?, ?, '?', -?";
    let values = params![i64::MIN, i64::MAX, odd, SqlValue::Null, -5_i64];
    let answer = ask(same, values).await.map_err(Fault::from)?;
    let expected = params![1_i64, 1_i64, odd, SqlValue::Null, "?", 5_i64];
    assert_eq!(answer, [[expected.to_vec()]]);
    let numbered = ask("SELECT ?2,?1,?2", params!["one", 2_i64]).await;
    let expected = params![2_i64, "one", 2_i64];
    assert_eq!(numbered.map_err(Fault::from)?, [[expected.to_vec()]]);

    // A service that an earlier version deployed has no such table, and asking adds none.
    assert_eq!(recorded_offer(&*remote).await?, None);
    assert_eq!(recorded_offer(&*remote).await?, None);
    record_offer(&*remote, "first").await?;
    remote
        .batch(vec![Statement::new(
            "UPDATE tenkacloud_offer SET at=7",
            &[],
        )])
        .await?;
    record_offer(&*remote, "first").await?;
    let first = recorded_offer(&*remote).await?;
    assert_eq!(first, Some((7, "first".to_owned())));
    record_offer(&*remote, odd).await?;
    let second = recorded_offer(&*remote).await?;
    assert!(second.is_some_and(|(at, body)| at > 7 && body == odd));

    create_organization(&*remote, "acme").await?;
    let organizations = "SELECT count(*) FROM tenkacloud_organizations";
    let refused = remote
        .batch(vec![
            Statement::new(
                "INSERT INTO tenkacloud_organizations(id,schema,base,generation,writers,due,holder,held_until)
                 VALUES('other',5,0,0,'',0,'',0)",
                &[],
            ),
            Statement::new("UPDATE tenkacloud_organizations SET generation=NULL", &[]),
        ])
        .await;
    assert!(
        matches!(&refused, Err(RemoteFault::Refused(_, instead)) if instead.is_empty()),
        "{refused:?}"
    );
    let count = ask(organizations, &[]).await.expect("count");
    assert_eq!(count[0][0], params![1_i64]);
    // With the refusal comes what holds instead, and nothing otherwise.
    for (own, answered) in [(None, false), (Some(0), true)] {
        let own = own.map_or(SqlValue::Null, SqlValue::Integer);
        let write = "UPDATE tenkacloud_organizations SET generation=? RETURNING generation";
        let write = vec![Statement::new(write, &[own])];
        let read = vec![
            Statement::new(organizations, &[]),
            Statement::new("SELECT 'read'", &[]),
        ];
        let found = match remote.batch_or(write, read).await {
            Ok(rows) => (true, rows),
            Err(RemoteFault::Refused(_, rows)) => (false, rows),
            Err(unknown) => return Err(unknown.into()),
        };
        let expected = if answered {
            vec![vec![params![0_i64].to_vec()]]
        } else {
            vec![
                vec![params![1_i64].to_vec()],
                vec![params!["read"].to_vec()],
            ]
        };
        assert_eq!(found, (answered, expected));
    }

    // Several processes write at once; everything is kept, and larger than any single answer.
    let first = host(connect()?)?;
    let second = host(connect()?)?;
    let insert = "INSERT INTO host_notes VALUES(?,?)";
    // A Battle's state may be nearly this large, and mostly quotes.
    let filled = |size: usize| format!("[{}0]", "\"x\",".repeat(size / 4));
    let large = filled(remote.largest() / 10 * 9);
    for index in 0..4_i64 {
        run(&first, insert, params![format!("large-{index}"), &large]).await?;
    }
    let small = (0..20_i64).map(|index| {
        let work = if index % 2 == 0 { &first } else { &second };
        async move { run(work, insert, params![format!("small-{index}"), "note"]).await }
    });
    for written in join_all(small).await {
        written?;
    }
    run(&second, "DELETE FROM host_notes WHERE id='large-0'", &[]).await?;
    let third = host(connect()?)?;
    for work in [&first, &second, &third] {
        let row = &run(work, COUNT, &[]).await?[0];
        assert_eq!(integer(row, 0)?, 23);
        assert_eq!(integer(row, 1)?, 3 * large.len() as i64 + 80);
    }
    let last = run(
        &third,
        "SELECT body FROM host_notes WHERE id='large-3'",
        &[],
    )
    .await?;
    assert!(text(&last[0], 0)? == large);

    // What cannot be stored is refused whole.
    let huge = filled(remote.largest());
    let refused = run(&third, "UPDATE host_notes SET body=?", params![huge]).await;
    let refused = refused.expect_err("too large");
    let refused = refused.host_error().expect("a refusal");
    assert_eq!((refused.status, &*refused.kind), (507, "state_over_budget"));
    assert_eq!(integer(&run(&third, COUNT, &[]).await?[0], 0)?, 23);

    // Text comes back as it was, whether it looks like JSON or not.
    let texts = [
        "",
        "null",
        "1",
        "\"quoted\"",
        "{",
        "{}",
        " {}",
        "{} ",
        "[1,2.50]",
        "{\"a\": 1e2 }",
        "[1],2",
        "{\"\u{e9}\":\"\\u00e9\\n\"}",
        "[\n]",
    ];
    for (index, each) in texts.iter().enumerate() {
        run(&first, insert, params![format!("text-{index}"), *each]).await?;
    }
    let read = "SELECT body FROM host_notes WHERE id LIKE 'text-%' ORDER BY rowid";
    for work in [&second, &host(connect()?)?] {
        let rows = run(work, read, &[]).await?;
        let found = rows
            .iter()
            .map(|row| text(row, 0))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(found, texts);
    }

    // More rows than one statement takes.
    let many = "WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM number WHERE n<150)
                INSERT INTO host_notes SELECT 'many-'||n,'note' FROM number";
    run(&first, many, &[]).await?;
    let less = "DELETE FROM host_notes WHERE id IN ('large-1','large-2')";
    run(&first, less, &[]).await?;
    let count = "SELECT count(*) FROM host_notes WHERE id LIKE 'many-%'";
    let found = run(&second, count, &[]).await?;
    assert_eq!(found, [params![150_i64]]);

    // All of it moves to another database, and comes back.
    let lease = Lease::acquire(&first.replica, "mover").await?;
    assert!(close(&first.replica, &lease.expect("lease")).await?);
    let archive = first.replica.export("mark").await?;
    assert!(delete_organization(&*remote, "acme").await?);
    restore(&*remote, &archive, "attempt").await?;
    let again = host(connect()?)?;
    let again = again.replica.export("mark").await?;
    let rows = |archive: Archive| -> Result<String> {
        let text = archive.to_text()?;
        Ok(text.split_once('\n').expect("a header").1.to_owned())
    };
    // The header differs: this one is served.
    assert!(rows(again)? == rows(archive)?);
    Ok(())
}
