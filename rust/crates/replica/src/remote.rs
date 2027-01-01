//! What the shared database holds, and the one kind of access this crate needs to it.

use std::ops::RangeInclusive;

use async_trait::async_trait;
use tenkacloud_core::db::{Row, SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::params;
use tenkacloud_https::message::Transport;

use crate::replica::columns;

/// A batch that did not answer until then is asked about again.
pub(crate) const DEADLINE_MS: u64 = 10_000;
/// How long a read waits that the server has no room for at the moment, each time twice as long.
const PAUSES_MS: RangeInclusive<u64> = 100..=3_200;
/// How many values one statement has at most. D1 takes no more.
pub(crate) const VALUES: usize = 100;

/// Every organization's rows, in the shape of the host's tables: `body` is the JSON array of the
/// columns of the row `id` in the table `name`, or NULL once that row was deleted. A column that holds
/// JSON is that JSON, any other text is a string. `due` is when
/// (in Unix seconds) the organization's unfinished work wants to be looked at, and `holder` the
/// one [`Lease`](crate::Lease) under which that happens until `held_until`. The table of operations
/// says what the operator did to which organization, also after it was deleted. Before the
/// generation `base` the organization was another one, if any: whoever knows that one starts over.
/// The table of the offer has the one answer to what the service can hold events with since its
/// latest deployment, `at` which time (in Unix seconds) that was.
pub const SCHEMA: [&str; 7] = [
    "CREATE TABLE IF NOT EXISTS tenkacloud_organizations(
       id TEXT PRIMARY KEY, schema INTEGER NOT NULL,
       base INTEGER NOT NULL, generation INTEGER NOT NULL, writers TEXT NOT NULL,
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
    "CREATE TABLE IF NOT EXISTS tenkacloud_operations(
       id INTEGER PRIMARY KEY, at INTEGER NOT NULL,
       organization TEXT NOT NULL, operation TEXT NOT NULL, generation INTEGER
     ) STRICT",
    "CREATE TABLE IF NOT EXISTS tenkacloud_offer(
       id INTEGER PRIMARY KEY CHECK(id=1), at INTEGER NOT NULL, body TEXT NOT NULL
     ) STRICT",
];

/// The version of the host tables whose rows this host reads and writes.
pub(crate) const HOST_SCHEMA: i64 = 5;
/// Instead of it, where nobody serves the organization.
pub(crate) const CLOSED: i64 = 0;
/// Nobody ever may, because only some of the rows are there.
pub(crate) const INCOMPLETE: i64 = -1;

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

/// The rows of each statement of a batch.
pub type Answer = Vec<Vec<Row>>;

#[derive(Debug)]
pub enum RemoteFault {
    /// The database refused the batch. Nothing of it was kept. With it comes what was to be read
    /// then, or nothing if that could not be read either.
    Refused(String, Answer),
    /// No answer: the batch may or may not have been kept.
    Unknown(String),
}

impl From<RemoteFault> for Fault {
    fn from(fault: RemoteFault) -> Self {
        match fault {
            RemoteFault::Refused(reason, _) => {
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
    /// The longest `body` that it keeps, in bytes.
    fn largest(&self) -> usize;

    /// Runs every statement in one transaction and answers with the rows of each. If the database
    /// refuses that, `otherwise` is read in another one: whoever is refused wants to know what
    /// holds instead, and asking again would take as long as the refusal did.
    async fn batch_or(
        &self,
        statements: Vec<Statement>,
        otherwise: Vec<Statement>,
    ) -> Result<Answer, RemoteFault>;

    async fn batch(&self, statements: Vec<Statement>) -> Result<Answer, RemoteFault> {
        self.batch_or(statements, Vec::new()).await
    }
}

pub(crate) fn only_reads(statements: &[Statement]) -> bool {
    statements.iter().all(|each| each.sql.starts_with("SELECT"))
}

/// The answer to a batch that `ask` sends. One that only `reads` is sent again after a while if the
/// server says that it cannot answer now. Whoever writes has to find out first what became of that.
/// A failure of `ask` itself is final.
pub(crate) async fn patiently(
    transport: &dyn Transport,
    reads: bool,
    ask: impl AsyncFn() -> Result<Result<Answer, RemoteFault>, RemoteFault>,
) -> Result<Answer, RemoteFault> {
    let mut pause = *PAUSES_MS.start();
    loop {
        let answered = ask().await?;
        let later =
            reads && matches!(answered, Err(RemoteFault::Unknown(_))) && PAUSES_MS.contains(&pause);
        if !later {
            return answered;
        }
        transport.elapsed(pause).await;
        pause *= 2;
    }
}

pub(crate) fn schema() -> Vec<Statement> {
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

/// The mark of the service that this database belongs to, once there is one.
pub async fn owner(remote: &dyn Remote) -> Result<Option<String>> {
    let mut statements = schema();
    statements.push(Statement::new("SELECT mark FROM tenkacloud_service", &[]));
    let answer = remote.batch(statements).await?;
    let owner = answer.last().and_then(|rows| rows.first());
    owner.map(|row| text(row, 0).map(str::to_owned)).transpose()
}

/// Adds an organization without rows. False if there is one already; it stays as it is. Nor does
/// anybody get the name of a deleted one: AWS accounts may still trust whoever has it.
pub async fn create_organization(remote: &dyn Remote, id: &str) -> Result<bool> {
    let mut statements = schema();
    statements.push(Statement::new(
        "INSERT INTO tenkacloud_organizations(
           id,schema,base,generation,writers,due,holder,held_until)
         SELECT ?1,?2,0,0,'',0,'',0 WHERE NOT EXISTS (
           SELECT 1 FROM tenkacloud_operations WHERE organization=?1 AND operation='deleted')
         ON CONFLICT(id) DO NOTHING RETURNING id",
        params![id, HOST_SCHEMA],
    ));
    let answer = remote.batch(statements).await?;
    Ok(answer.last().is_some_and(|rows| !rows.is_empty()))
}

/// Writes down what the service offers from now on. The time stays while that is the same.
pub async fn record_offer(remote: &dyn Remote, body: &str) -> Result<()> {
    let mut statements = schema();
    statements.push(Statement::new(
        "INSERT INTO tenkacloud_offer(id,at,body) VALUES(1,unixepoch(),?)
         ON CONFLICT(id) DO UPDATE SET at=excluded.at,body=excluded.body WHERE body<>excluded.body",
        params![body],
    ));
    remote.batch(statements).await?;
    Ok(())
}

/// What the service offers, and since when. Nothing if an earlier version deployed it. This changes
/// nothing, not even the tables.
pub async fn recorded_offer(remote: &dyn Remote) -> Result<Option<(i64, String)>> {
    let known = "SELECT 1 FROM sqlite_master WHERE type='table' AND name='tenkacloud_offer'";
    let known = remote.batch(vec![Statement::new(known, &[])]).await?;
    if known.iter().all(Vec::is_empty) {
        return Ok(None);
    }
    let offer = Statement::new("SELECT at,body FROM tenkacloud_offer", &[]);
    let answer = remote.batch(vec![offer]).await?;
    let offer = answer.iter().flatten().next();
    offer
        .map(|row| Ok((integer(row, 0)?, text(row, 1)?.to_owned())))
        .transpose()
}

/// The digests of the catalogs whose files the problems of unfinished events show. Those files have
/// to stay deployed.
pub async fn editions_in_use(remote: &dyn Remote) -> Result<Vec<String>> {
    let used = Statement::new(
        "SELECT DISTINCT substr(problem.value,instr(problem.value,?1)+length(?1),64) AS digest
         FROM tenkacloud_rows AS event, json_each(event.body,'$[1].problems') AS problem
         WHERE event.name='host_events' AND json_extract(event.body,'$[1].status')<>'ARCHIVED'
           AND instr(problem.value,?1) ORDER BY digest",
        params!["/assets/problems/"],
    );
    let answer = remote.batch(vec![used]).await?;
    let digests = answer.iter().flatten();
    digests.map(|row| text(row, 0).map(str::to_owned)).collect()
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
           AND json_type(pinned.body,'$[1].digest') IS NOT NULL ORDER BY id",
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

/// Whether the record of any retained environment says this of itself.
async fn retained(remote: &dyn Remote, said: &str) -> Result<bool> {
    let retained = Statement::new(
        "SELECT 1 FROM tenkacloud_rows WHERE name='host_jobs'
         AND instr(json_extract(body,'$[4].unit'),?) LIMIT 1",
        params![said],
    );
    let answer = remote.batch(vec![retained]).await?;
    Ok(answer.iter().any(|rows| !rows.is_empty()))
}

/// Whether exercises that only the operator's AWS key can remove still exist: stacks, those of
/// composite exercises too, and what Google Cloud lets the operator's AWS identity do.
pub async fn stacks_in_use(remote: &dyn Remote) -> Result<bool> {
    Ok(retained(remote, r#""kind":"cloudformation""#).await?
        || retained(remote, r#""provider":"aws""#).await?
        || retained(remote, r#""provider":"gcp""#).await?)
}

/// Whether exercises in clouds other than AWS, or in several, still exist.
pub async fn clouds_in_use(remote: &dyn Remote) -> Result<bool> {
    retained(remote, r#""kind":"cloud""#).await
}
