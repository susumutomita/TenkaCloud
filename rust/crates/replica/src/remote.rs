//! What the shared database holds, and the one kind of access this crate needs to it.

use async_trait::async_trait;
use tenkacloud_core::db::{Row, SqlValue, text};
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::params;

use crate::replica::columns;

/// Every organization's rows, in the shape of the host's tables: `body` is the JSON array of the
/// columns of the row `id` in the table `name`, or NULL once that row was deleted. A column that holds
/// JSON is that JSON, any other text is a string. `due` is when
/// (in Unix seconds) the organization's unfinished work wants to be looked at, and `holder` the
/// one [`Lease`](crate::Lease) under which that happens until `held_until`.
pub const SCHEMA: [&str; 5] = [
    "CREATE TABLE IF NOT EXISTS tenkacloud_organizations(
       id TEXT PRIMARY KEY, schema INTEGER NOT NULL,
       generation INTEGER NOT NULL, writers TEXT NOT NULL,
       due INTEGER NOT NULL, holder TEXT NOT NULL, held_until INTEGER NOT NULL
     ) STRICT",
    "CREATE INDEX IF NOT EXISTS tenkacloud_organizations_due
       ON tenkacloud_organizations(due)",
    "CREATE TABLE IF NOT EXISTS tenkacloud_rows(
       organization TEXT NOT NULL REFERENCES tenkacloud_organizations(id),
       name TEXT NOT NULL, id INTEGER NOT NULL, generation INTEGER NOT NULL, body TEXT,
       PRIMARY KEY(organization, name, id)
     ) STRICT, WITHOUT ROWID",
    "CREATE INDEX IF NOT EXISTS tenkacloud_rows_generation
       ON tenkacloud_rows(organization, generation)",
    "CREATE TABLE IF NOT EXISTS tenkacloud_service(
       id INTEGER PRIMARY KEY CHECK(id=1), mark TEXT NOT NULL
     ) STRICT",
];

/// The version of the host tables whose rows this host reads and writes.
pub(crate) const HOST_SCHEMA: i64 = 5;

pub struct Statement {
    pub sql: String,
    pub values: Vec<SqlValue>,
}

impl Statement {
    pub fn new(sql: impl Into<String>, values: &[SqlValue]) -> Self {
        Self {
            sql: sql.into(),
            values: values.to_vec(),
        }
    }
}

#[derive(Debug)]
pub enum RemoteFault {
    /// The database refused the batch. Nothing of it was kept.
    Refused(String),
    /// No answer: the batch may or may not have been kept.
    Unknown(String),
}

impl From<RemoteFault> for Fault {
    fn from(fault: RemoteFault) -> Self {
        match fault {
            RemoteFault::Refused(reason) => {
                Self::internal(format!("The database refused: {reason}"))
            }
            // The reason can name the database; it belongs in the log of the caller only.
            RemoteFault::Unknown(_) => refuse_as(
                503,
                "The database did not answer. Retry.",
                "database_unavailable",
            ),
        }
    }
}

#[async_trait(?Send)]
pub trait Remote {
    /// Runs every statement in one transaction and answers with the rows of each.
    async fn batch(&self, statements: Vec<Statement>) -> Result<Vec<Vec<Row>>, RemoteFault>;
}

fn schema() -> Vec<Statement> {
    let tables = SCHEMA.iter();
    tables.map(|table| Statement::new(*table, &[])).collect()
}

/// Prepares the database for the service whose key has this `mark`. False if it is another
/// service's: what that one sealed, nobody could read with a new key.
pub async fn claim_database(remote: &dyn Remote, mark: &str) -> Result<bool> {
    let mut statements = schema();
    statements.push(Statement::new(
        "INSERT INTO tenkacloud_service(id,mark) VALUES(1,?) ON CONFLICT(id) DO NOTHING",
        params![mark],
    ));
    statements.push(Statement::new("SELECT mark FROM tenkacloud_service", &[]));
    let answer = remote.batch(statements).await?;
    let owner = answer.last().and_then(|rows| rows.first());
    Ok(owner
        .map(|row| text(row, 0))
        .transpose()?
        .is_some_and(|owner| owner == mark))
}

/// Adds an organization without rows. False if there is one already; it stays as it is.
pub async fn create_organization(remote: &dyn Remote, id: &str) -> Result<bool> {
    let mut statements = schema();
    statements.push(Statement::new(
        "INSERT INTO tenkacloud_organizations(id,schema,generation,writers,due,holder,held_until)
         VALUES(?,?,0,'',0,'',0) ON CONFLICT(id) DO NOTHING RETURNING id",
        params![id, HOST_SCHEMA],
    ));
    let answer = remote.batch(statements).await?;
    Ok(answer.last().is_some_and(|rows| !rows.is_empty()))
}

/// The definitions of the Battles that unfinished events of any organization were made with, each
/// once. Their code has to stay deployed.
pub async fn battles_in_use(remote: &dyn Remote) -> Result<Vec<String>> {
    let used = Statement::new(
        "SELECT DISTINCT json_extract(pinned.body,'$[0]') AS id
         FROM tenkacloud_rows AS pinned JOIN tenkacloud_rows AS event
           ON event.organization=pinned.organization AND event.name='host_events'
           AND json_extract(event.body,'$[1].status')<>'ARCHIVED'
           AND instr(event.body,json_extract(pinned.body,'$[0]'))
         WHERE pinned.name='host_definitions'
           AND json_extract(pinned.body,'$[1].kind')='coordination' ORDER BY id",
        &[],
    );
    let answer = remote.batch(vec![used]).await?;
    let mut definitions = Vec::new();
    for row in answer.iter().flatten() {
        // Each is large, and an answer is not.
        let definition = Statement::new(
            "SELECT body FROM tenkacloud_rows
             WHERE name='host_definitions' AND json_extract(body,'$[0]')=? LIMIT 1",
            params![text(row, 0)?],
        );
        let answer = remote.batch(vec![definition]).await?;
        for row in answer.iter().flatten() {
            definitions.push(text(&columns(text(row, 0)?)?, 1)?.to_owned());
        }
    }
    Ok(definitions)
}

/// Whether exercises in AWS accounts, that only the operator's key can remove, still exist.
pub async fn stacks_in_use(remote: &dyn Remote) -> Result<bool> {
    let retained = Statement::new(
        "SELECT 1 FROM tenkacloud_rows WHERE name='host_jobs'
         AND instr(json_extract(body,'$[4].unit'),'\"kind\":\"cloudformation\"') LIMIT 1",
        &[],
    );
    let answer = remote.batch(vec![retained]).await?;
    Ok(answer.iter().any(|rows| !rows.is_empty()))
}

/// The names of all organizations.
pub async fn organizations(remote: &dyn Remote) -> Result<Vec<String>> {
    let names = Statement::new("SELECT id FROM tenkacloud_organizations ORDER BY id", &[]);
    let answer = remote.batch(vec![names]).await?;
    let rows = answer.iter().flatten();
    rows.map(|row| text(row, 0).map(str::to_owned)).collect()
}
