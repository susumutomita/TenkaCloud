//! D1 as a Worker or Cloudflare's API reaches it, against a double with the limits of its
//! documentation.

mod contract;

use contract::contract;
use std::rc::Rc;
use tenkacloud_core::error::Result;
use tenkacloud_replica::{Remote, RemoteFault, Statement};
#[path = "support/d1.rs"]
mod fixture;
use fixture::*;
#[tokio::test]
async fn organizations_live_in_d1_within_its_limits() -> Result<()> {
    let database = Database::new()?;
    contract(|| Ok(Rc::new(open(&database)))).await
}

/// Only a statement that D1 itself refused is known to have changed nothing. A read is asked again,
/// and what became of a write has to be found out first.
#[tokio::test(start_paused = true)]
async fn only_a_refused_statement_is_final_in_d1() -> Result<()> {
    let database = Database::new()?;
    let remote = open(&database);
    let write = "CREATE TABLE IF NOT EXISTS once(id TEXT) STRICT";
    let refused = "D1_ERROR: NOT NULL constraint failed: a.b: SQLITE_CONSTRAINT";
    let cases = [
        (
            "D1_ERROR: no such table: a: SQLITE_ERROR",
            "SELECT 1",
            1,
            "refused",
        ),
        (refused, write, 1, "refused"),
        ("D1_ERROR: Network connection lost.", "SELECT 1", 2, "read"),
        ("D1_ERROR: D1 DB is overloaded.", "SELECT 1", 2, "read"),
        ("D1_ERROR: Network connection lost.", write, 1, "unknown"),
        ("silence", "SELECT 1", 2, "read"),
        ("silence", write, 1, "unknown"),
    ];
    for (instead, sql, asked, expected) in cases {
        database.instead.replace(vec![Some(instead)]);
        database.asked.set(0);
        let answer = remote.batch(vec![Statement::new(sql, &[])]).await;
        let found = match &answer {
            Ok(_) => "read",
            Err(RemoteFault::Refused(..)) => "refused",
            Err(RemoteFault::Unknown(_)) => "unknown",
        };
        let what = (instead, sql);
        assert_eq!((found, database.asked.get()), (expected, asked), "{what:?}");
    }
    Ok(())
}
