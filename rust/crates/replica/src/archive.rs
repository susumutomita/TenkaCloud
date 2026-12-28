//! One organization as a whole: as text, back from it, and out of the database.
//!
//! Nobody serves an organization that is closed. That is how it moves from one database to another
//! without two hosts ever working on the same events.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tenkacloud_core::db::{Row, integer, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::{bail, fail, params};

use crate::lease::Lease;
use crate::remote::{CLOSED, HOST_SCHEMA, INCOMPLETE, Remote, Statement, VALUES, schema};
use crate::replica::Replica;

const FORMAT: &str = "tenkacloud-organization/1";
/// Whoever is signed in right now signs in again.
const LEFT_OUT: [&str; 2] = ["host_member_sessions", "host_sessions"];
/// About how much one transaction writes.
const PART: usize = 2_000_000;
/// How many rows one statement writes, with five values for each.
const ROWS: usize = VALUES / 5;
/// How many rows one transaction deletes.
const DELETED: i64 = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    format: String,
    organization: String,
    schema: i64,
    /// The mark of the service that sealed the secrets in the rows.
    service: String,
    closed: bool,
    rows: usize,
    digest: String,
}

/// All that an organization stores, as of one moment. The first line of its text says what it is,
/// each other one is a row: its table, its number and its columns.
#[derive(Debug, Clone)]
pub struct Archive {
    header: Header,
    rows: String,
}

struct Line<'a> {
    table: &'a str,
    id: i64,
    columns: Cow<'a, str>,
}

impl Archive {
    pub fn parse(archive: &str) -> Result<Self> {
        let (header, rows) = archive.split_once('\n').unwrap_or_default();
        let Ok(header) = serde_json::from_str::<Header>(header) else {
            fail!("This is not an exported organization.");
        };
        if header.format != FORMAT || header.schema != HOST_SCHEMA {
            fail!("This organization was exported by another version of TenkaCloud.");
        }
        if header.rows != rows.lines().count() || header.digest != sha256_hex(rows) {
            fail!("The exported organization is incomplete or was changed.");
        }
        Ok(Self {
            header,
            rows: rows.to_owned(),
        })
    }
    pub fn organization(&self) -> &str {
        &self.header.organization
    }
    pub fn service(&self) -> &str {
        &self.header.service
    }
    /// Whether nobody served the organization any more when this was written.
    pub fn closed(&self) -> bool {
        self.header.closed
    }
    pub fn len(&self) -> usize {
        self.header.rows
    }
    pub fn is_empty(&self) -> bool {
        self.header.rows == 0
    }
    pub fn to_text(&self) -> Result<String> {
        Ok(format!(
            "{}\n{}",
            serde_json::to_string(&self.header)?,
            self.rows
        ))
    }
    fn lines(&self) -> impl Iterator<Item = Result<Line<'_>>> {
        self.rows.lines().map(|line| {
            let (table, id, columns): (&str, i64, &RawValue) = serde_json::from_str(line)?;
            // A string holds what does not fit on a line, to the letter: digests depend on it.
            let columns = match columns.get() {
                text if text.starts_with('"') => Cow::Owned(serde_json::from_str(text)?),
                array => Cow::Borrowed(array),
            };
            Ok(Line { table, id, columns })
        })
    }
}

/// Whether an organization is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    /// Being restored or deleted. Doing that again finishes it.
    Incomplete,
}

fn state_of(schema: i64) -> State {
    match schema {
        CLOSED => State::Closed,
        INCOMPLETE => State::Incomplete,
        _ => State::Open,
    }
}

/// Every organization with its state.
pub async fn organizations(remote: &dyn Remote) -> Result<Vec<(String, State)>> {
    let all = Statement::new(
        "SELECT id,schema FROM tenkacloud_organizations ORDER BY id",
        &[],
    );
    let answer = remote.batch(vec![all]).await?;
    let state = |row: &Row| Ok((text(row, 0)?.to_owned(), state_of(integer(row, 1)?)));
    answer.iter().flatten().map(state).collect()
}

/// None if there is no such organization.
pub async fn state(remote: &dyn Remote, organization: &str) -> Result<Option<State>> {
    let all = organizations(remote).await?;
    let found = all.into_iter().find(|(name, _)| name == organization);
    Ok(found.map(|(_, state)| state))
}

fn noted(organization: &str, operation: &str) -> Statement {
    Statement::new(
        "INSERT INTO tenkacloud_operations(at,organization,operation) VALUES(unixepoch(),?,?)",
        params![organization, operation],
    )
}

/// Writes down what the operator of the service did to an organization.
pub async fn note(remote: &dyn Remote, organization: &str, operation: &str) -> Result<()> {
    let mut statements = schema();
    statements.push(noted(organization, operation));
    remote.batch(statements).await?;
    Ok(())
}

/// When (in Unix seconds) the operator did what to which organization, the latest first.
pub async fn operations(remote: &dyn Remote) -> Result<Vec<(i64, String, String)>> {
    let mut statements = schema();
    statements.push(Statement::new(
        "SELECT at,organization,operation FROM tenkacloud_operations ORDER BY id DESC LIMIT 1000",
        &[],
    ));
    let answer = remote.batch(statements).await?;
    let rows = answer.last().into_iter().flatten();
    rows.map(|row| {
        Ok((
            integer(row, 0)?,
            text(row, 1)?.to_owned(),
            text(row, 2)?.to_owned(),
        ))
    })
    .collect()
}

/// Ends serving the organization, whose unfinished work this process has the right to do: nobody
/// else is in the middle of any. False if that right was lost.
pub async fn close(replica: &Replica, lease: &Lease) -> Result<bool> {
    let mut statements = schema();
    // Whatever anybody computed before is outdated by the generation.
    statements.push(Statement::new(
        "UPDATE tenkacloud_organizations
         SET schema=?, generation=generation+1, holder='', held_until=0, due=?
         WHERE id=? AND holder=? AND schema=? RETURNING id",
        params![
            CLOSED,
            i64::MAX,
            replica.organization(),
            &*lease.holder,
            HOST_SCHEMA
        ],
    ));
    let answer = replica.remote().batch(statements).await?;
    Ok(answer.last().is_some_and(|rows| !rows.is_empty()))
}

/// Has a closed organization served again. False unless it was closed.
pub async fn reopen(remote: &dyn Remote, organization: &str) -> Result<bool> {
    let statement = Statement::new(
        "UPDATE tenkacloud_organizations SET schema=?, due=0 WHERE id=? AND schema=? RETURNING id",
        params![HOST_SCHEMA, organization, CLOSED],
    );
    let answer = remote.batch(vec![statement]).await?;
    Ok(answer.iter().any(|rows| !rows.is_empty()))
}

/// Writes the organization into a database that has none of its name. `attempt` names this call and
/// nothing else. Until all of it is there nobody serves it.
pub async fn restore(remote: &dyn Remote, archive: &Archive, attempt: &str) -> Result<()> {
    let organization = archive.organization();
    for line in archive.lines() {
        if line?.columns.len() > remote.largest() {
            fail!("A part of {organization} is larger than this database can keep.");
        }
    }
    let mut statements = schema();
    statements.push(Statement::new(
        "INSERT INTO tenkacloud_organizations(
           id,schema,base,generation,writers,due,holder,held_until)
         SELECT ?1,?2,later,later,?3,?4,'',0 FROM (
           SELECT coalesce(max(generation),0)+1 AS later FROM tenkacloud_operations
           WHERE organization=?1) WHERE true
         ON CONFLICT(id) DO UPDATE
         SET writers=excluded.writers, base=generation+1, generation=generation+1
         WHERE schema=excluded.schema RETURNING generation",
        params![organization, INCOMPLETE, attempt, i64::MAX],
    ));
    let answer = remote.batch(statements).await?;
    let Some(begun) = answer.last().and_then(|rows| rows.first()) else {
        bail!(409, "The organization {organization} already exists.");
    };
    let generation = integer(begun, 0)?;
    clear(remote, organization).await?;
    // Refuses the whole transaction once somebody else began to do the same.
    let mine = || {
        Statement::new(
            "UPDATE tenkacloud_organizations
             SET generation=CASE WHEN writers=? AND schema=? THEN generation END WHERE id=?",
            params![attempt, INCOMPLETE, organization],
        )
    };
    let mut lines = archive.lines().peekable();
    while lines.peek().is_some() {
        let mut statements = vec![mine()];
        let mut size = 0;
        while size < PART && lines.peek().is_some() {
            let mut values = Vec::new();
            for line in lines.by_ref().take(ROWS) {
                let line = line?;
                size += line.columns.len();
                values.extend_from_slice(params![
                    organization,
                    line.table,
                    line.id,
                    generation,
                    &*line.columns
                ]);
                if size >= PART {
                    break;
                }
            }
            let slots = vec!["(?,?,?,?,?)"; values.len() / 5].join(",");
            let insert = format!(
                "INSERT INTO tenkacloud_rows(organization,name,id,generation,body) VALUES{slots}"
            );
            statements.push(Statement {
                sql: insert,
                values,
            });
        }
        remote.batch(statements).await?;
    }
    let served = Statement::new(
        "UPDATE tenkacloud_organizations SET schema=?, writers='', due=0 WHERE id=?",
        params![HOST_SCHEMA, organization],
    );
    remote
        .batch(vec![mine(), served, noted(organization, "restored")])
        .await?;
    Ok(())
}

async fn clear(remote: &dyn Remote, organization: &str) -> Result<()> {
    loop {
        let part = Statement::new(
            "DELETE FROM tenkacloud_rows WHERE organization=?1 AND (name,id) IN
               (SELECT name,id FROM tenkacloud_rows WHERE organization=?1 LIMIT ?2) RETURNING id",
            params![organization, DELETED],
        );
        let answer = remote.batch(vec![part]).await?;
        if answer.iter().all(Vec::is_empty) {
            return Ok(());
        }
    }
}

/// Deletes an organization that nobody serves. False if somebody does, or if there is none.
pub async fn delete_organization(remote: &dyn Remote, organization: &str) -> Result<bool> {
    let mut statements = schema();
    statements.push(Statement::new(
        "UPDATE tenkacloud_organizations SET schema=?, writers='' WHERE id=? AND schema IN (?,?)
         RETURNING id",
        params![INCOMPLETE, organization, CLOSED, INCOMPLETE],
    ));
    let answer = remote.batch(statements).await?;
    if answer.last().is_none_or(Vec::is_empty) {
        return Ok(false);
    }
    clear(remote, organization).await?;
    let delete = Statement::new(
        "DELETE FROM tenkacloud_organizations WHERE id=? AND schema=?",
        params![organization, INCOMPLETE],
    );
    // Processes can still know the organization as it was. One restored later begins after that.
    let deleted = Statement::new(
        "INSERT INTO tenkacloud_operations(at,organization,operation,generation)
         SELECT unixepoch(),id,'deleted',generation FROM tenkacloud_organizations WHERE id=?",
        params![organization],
    );
    remote.batch(vec![deleted, delete]).await?;
    Ok(true)
}

impl Replica {
    /// Everything that the organization stores now, whether or not it is served. `service` is the
    /// mark of the database.
    pub async fn export(&self, service: &str) -> Result<Archive> {
        self.read_closed();
        self.pull().await?;
        let mut rows = String::new();
        let mut count = 0;
        for ((table, id), columns) in self.sorted_rows() {
            if LEFT_OUT.contains(&&*table) {
                continue;
            }
            let columns = match columns.contains('\n') {
                true => serde_json::to_string(&*columns)?.into(),
                false => columns,
            };
            rows.push_str(&format!("[\"{table}\",{id},{columns}]\n"));
            count += 1;
        }
        Ok(Archive {
            header: Header {
                format: FORMAT.into(),
                organization: self.organization().into(),
                schema: HOST_SCHEMA,
                service: service.into(),
                closed: self.is_closed(),
                rows: count,
                digest: sha256_hex(&rows),
            },
            rows,
        })
    }

    /// Reads the archive into memory only, and refuses what no host of this version wrote.
    pub fn load(&self, archive: &Archive) -> Result<()> {
        if self.organization() != archive.organization() {
            fail!("This is another organization's.");
        }
        for line in archive.lines() {
            let line = line?;
            self.load_row(line.table, line.id, &line.columns)?;
        }
        self.check()
    }
}
