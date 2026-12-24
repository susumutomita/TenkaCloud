//! One organization's rows in memory, and their way to the shared database and back.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::Value;
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::js::hex;
use tenkacloud_core::platform::{Platform, random_below};
use tenkacloud_core::{fail, params};
use tenkacloud_sqlite::{LocalDatabase, Touched};

use crate::lease::Lease;
use crate::remote::{HOST_SCHEMA, Remote, RemoteFault, Statement};

const COMMIT_ATTEMPTS: usize = 3;
/// How often a waiting request looks whether it may commit, and how long one that never comes back
/// can keep the others from it.
const TURN_MS: u64 = 3;
const ABANDONED_MS: i64 = 10_000;
/// By how much each further attempt can wait longer for other processes.
const BACKOFF_MS: u64 = 10;

pub(crate) type RowId = (Rc<str>, i64);

/// One written row. `before` is what the writer saw, `after` what it left; `None` is no row.
#[derive(Debug, Clone)]
pub(crate) struct Change {
    pub row: RowId,
    pub before: Option<Rc<str>>,
    pub after: Option<Rc<str>>,
}

/// Why a commit did not happen.
pub(crate) enum Rejected {
    /// Others changed the organization since the changes were computed.
    Outdated,
    Failed(Fault),
}

impl From<Fault> for Rejected {
    fn from(fault: Fault) -> Self {
        Self::Failed(fault)
    }
}

impl From<RemoteFault> for Rejected {
    fn from(fault: RemoteFault) -> Self {
        Self::Failed(fault.into())
    }
}

pub(crate) fn outdated() -> Fault {
    refuse_as(
        409,
        "Another operation changed the same data first. Review the current state and retry.",
        "concurrent_change",
    )
}

struct Table {
    name: Rc<str>,
    columns: String,
    slots: String,
}

/// Between two sections of work the database in memory holds exactly the rows of `generation`.
pub struct Replica {
    remote: Rc<dyn Remote>,
    organization: String,
    database: Rc<LocalDatabase>,
    touched: Touched,
    tables: Vec<Table>,
    rows: RefCell<HashMap<RowId, Rc<str>>>,
    generation: Cell<i64>,
    platform: Rc<dyn Platform>,
    /// Since when somebody in this process has been committing. It spares competing with oneself;
    /// the generation is what keeps commits apart. Nobody is woken when it ends: where a process
    /// serves requests, none of them may depend on another, which can be dropped at any time.
    committing: Cell<Option<i64>>,
}

/// The right to commit; whoever holds it computes on the latest rows of this process.
pub(crate) struct Turn<'a> {
    replica: &'a Replica,
    since: i64,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let committing = &self.replica.committing;
        if committing.get() == Some(self.since) {
            committing.set(None);
        }
    }
}

impl Replica {
    /// `prepare` creates the host's tables in an empty database, and nothing else.
    pub fn new(
        remote: Rc<dyn Remote>,
        platform: Rc<dyn Platform>,
        organization: &str,
        prepare: impl FnOnce(Rc<dyn SqlDatabase>) -> Result<()>,
    ) -> Result<Self> {
        let database = Rc::new(LocalDatabase::memory()?);
        prepare(Rc::clone(&database) as _)?;
        let tables = tables(&database)?;
        for table in &tables {
            let count = format!("SELECT count(*) FROM {}", table.name);
            if integer(&database.query(&count, &[])?[0], 0)? != 0 {
                fail!("A new host already has rows in {}.", table.name);
            }
        }
        Ok(Self {
            touched: database.watch()?,
            remote,
            organization: organization.to_owned(),
            database,
            tables,
            rows: RefCell::default(),
            generation: Cell::new(0),
            platform,
            committing: Cell::default(),
        })
    }

    pub fn database(&self) -> Rc<dyn SqlDatabase> {
        Rc::clone(&self.database) as _
    }
    pub fn organization(&self) -> &str {
        &self.organization
    }
    pub(crate) fn remote(&self) -> &dyn Remote {
        &*self.remote
    }
    pub(crate) fn generation(&self) -> i64 {
        self.generation.get()
    }
    pub(crate) async fn commit_turn(&self) -> Turn<'_> {
        loop {
            let now = self.platform.now();
            let since = self.committing.get();
            if since.is_none_or(|since| now - since >= ABANDONED_MS) {
                self.committing.set(Some(now));
                return Turn {
                    replica: self,
                    since: now,
                };
            }
            self.platform.sleep(TURN_MS).await;
        }
    }
    /// A name that recognizes one commit, or one lease, again.
    pub fn draw_name(&self) -> String {
        let mut bytes = [0; 16];
        self.platform.random(&mut bytes);
        hex(&bytes)
    }
    /// Lets others finish before the next attempt, each time for longer. One attempt more is
    /// enough when only this process was in the way.
    pub(crate) async fn back_off(&self, attempt: u64) -> Result<()> {
        if attempt > 0 {
            let most = u32::try_from(attempt * BACKOFF_MS).unwrap_or(u32::MAX);
            let pause = random_below(&*self.platform, most);
            self.platform.sleep(u64::from(pause)).await;
            self.pull().await?;
        }
        Ok(())
    }

    /// Everything committed before this call is in memory afterwards.
    pub async fn pull(&self) -> Result<()> {
        self.refresh().await.map(drop)
    }

    /// [`Replica::pull`], and who holds the lease.
    async fn refresh(&self) -> Result<String> {
        let since = self.generation();
        let current = Statement::new(
            "SELECT generation,schema,holder FROM tenkacloud_organizations WHERE id=?",
            params![&self.organization],
        );
        let rows = Statement::new(
            "SELECT name,id,body FROM tenkacloud_rows
             WHERE organization=? AND generation>? AND (?=1 OR body IS NOT NULL)",
            params![&self.organization, since, i64::from(since > 0)],
        );
        let mut answer = self.remote.batch(vec![current, rows]).await?.into_iter();
        let organization = answer.next().unwrap_or_default();
        let Some(organization) = organization.first() else {
            return Err(refuse(404, "Unknown organization."));
        };
        if integer(organization, 1)? != HOST_SCHEMA {
            fail!("The organization's rows belong to another version of the host.");
        }
        let latest = integer(organization, 0)?;
        let holder = text(organization, 2)?.to_owned();
        // Others in this process may have learned more while the answer was on its way.
        if latest <= self.generation() {
            return Ok(holder);
        }
        let rows = answer.next().unwrap_or_default();
        let rows = rows.iter().map(|row| {
            let body = match row.get(2) {
                Some(SqlValue::Null) => None,
                _ => Some(Rc::from(text(row, 2)?)),
            };
            Ok((self.table(text(row, 0)?)?, integer(row, 1)?, body))
        });
        self.adopt(&rows.collect::<Result<Vec<_>>>()?)?;
        self.generation.set(latest);
        Ok(holder)
    }

    fn table(&self, name: &str) -> Result<&Table> {
        let found = self.tables.iter().find(|table| &*table.name == name);
        found.ok_or_else(|| Fault::internal(format!("The host has no table {name}.")))
    }

    /// Replaces rows in memory by committed ones.
    fn adopt(&self, changes: &[(&Table, i64, Option<Rc<str>>)]) -> Result<()> {
        self.replace(changes)?;
        let mut rows = self.rows.borrow_mut();
        for (table, id, body) in changes {
            let row = (Rc::clone(&table.name), *id);
            match body {
                Some(body) => rows.insert(row, Rc::clone(body)),
                None => rows.remove(&row),
            };
        }
        Ok(())
    }

    /// The rows are committed ones, so what one row requires of another already held where they
    /// were written; in between, it need not.
    fn replace(&self, changes: &[(&Table, i64, Option<Rc<str>>)]) -> Result<()> {
        self.database.exec("PRAGMA foreign_keys=OFF; BEGIN")?;
        let written: Result<()> = (|| {
            for (table, id, _) in changes {
                let delete = format!("DELETE FROM {} WHERE rowid=?", table.name);
                self.database.query(&delete, params![*id])?;
            }
            for (table, id, body) in changes {
                let Some(body) = body else { continue };
                let mut values = vec![SqlValue::Integer(*id)];
                values.extend(columns(body)?);
                let insert = format!(
                    "INSERT INTO {}(rowid,{}) VALUES(?,{})",
                    table.name, table.columns, table.slots
                );
                self.database.query(&insert, &values)?;
            }
            self.database.exec("COMMIT")
        })();
        if written.is_err() {
            self.database.exec("ROLLBACK")?;
        }
        self.database.exec("PRAGMA foreign_keys=ON")?;
        self.touched.take();
        written
    }

    fn row(&self, table: &Table, id: i64) -> Result<Option<Rc<str>>> {
        let select = format!("SELECT {} FROM {} WHERE rowid=?", table.columns, table.name);
        let rows = self.database.query(&select, params![id])?;
        rows.first().map(body).transpose()
    }

    /// What a section of work wrote. The database in memory returns to the committed rows, so no
    /// other work ever sees a change that is not durable yet.
    pub(crate) fn take_changes(&self) -> Result<Vec<Change>> {
        let mut changes = Vec::new();
        let mut undo = Vec::new();
        for (name, id) in self.touched.take() {
            let table = self.table(&name)?;
            let row = (Rc::clone(&table.name), id);
            let before = self.rows.borrow().get(&row).cloned();
            let after = self.row(table, id)?;
            if before != after {
                undo.push((table, id, before.clone()));
                changes.push(Change { row, before, after });
            }
        }
        if !undo.is_empty() {
            self.replace(&undo)?;
        }
        Ok(changes)
    }

    /// Makes `changes`, computed on `generation`, durable. The caller holds the turn to commit.
    /// Under a lease nothing is written once somebody else holds it. Whoever was outdated has the
    /// latest rows afterwards.
    pub(crate) async fn commit(
        &self,
        changes: &[Change],
        generation: i64,
        lease: Option<&Lease>,
    ) -> Result<(), Rejected> {
        let writer = &self.draw_name();
        if self.generation() != generation {
            return Err(Rejected::Outdated);
        }
        let next = generation + 1;
        let rows: Vec<Value> = changes
            .iter()
            .map(|change| {
                let (name, id) = &change.row;
                Value::Array(vec![
                    (&**name).into(),
                    (*id).into(),
                    change.after.as_deref().into(),
                ])
            })
            .collect();
        let rows = Value::Array(rows).to_string();
        let mut reason = String::new();
        for _ in 0..COMMIT_ATTEMPTS {
            match self.write(&rows, generation, writer, lease).await {
                Ok(()) => {
                    if self.generation() == generation {
                        let rows = changes.iter().map(|change| {
                            let (name, id) = &change.row;
                            Ok((self.table(name)?, *id, change.after.clone()))
                        });
                        self.adopt(&rows.collect::<Result<Vec<_>>>()?)?;
                        self.generation.set(next);
                    }
                    return Ok(());
                }
                Err(RemoteFault::Refused(refused)) => {
                    // The only constraint such a batch can break is that of the generation.
                    let holder = self.refresh().await?;
                    let lost = lease.is_some_and(|lease| *lease.holder != *holder);
                    return Err(if lost {
                        Rejected::Failed(outdated())
                    } else if self.generation() == generation {
                        RemoteFault::Refused(refused).into()
                    } else {
                        Rejected::Outdated
                    });
                }
                Err(RemoteFault::Unknown(unknown)) => reason = unknown,
            }
        }
        Err(RemoteFault::Unknown(reason).into())
    }

    async fn write(
        &self,
        rows: &str,
        generation: i64,
        writer: &str,
        lease: Option<&Lease>,
    ) -> Result<(), RemoteFault> {
        let holder = lease.map_or(SqlValue::Null, |lease| (&*lease.holder).into());
        // Whatever was written may be work to look at.
        let advance = Statement::new(
            "UPDATE tenkacloud_organizations
             SET generation=CASE WHEN (generation=? OR (generation=? AND writer=?))
                   AND coalesce(?=holder,1) THEN ? END,
                 writer=?, due=0 WHERE id=? RETURNING generation",
            params![
                generation,
                generation + 1,
                writer,
                holder,
                generation + 1,
                writer,
                &self.organization
            ],
        );
        let write = Statement::new(
            "INSERT INTO tenkacloud_rows(organization,name,id,generation,body)
             SELECT ?,json_extract(value,'$[0]'),json_extract(value,'$[1]'),?,json_extract(value,'$[2]')
             FROM json_each(?) WHERE true
             ON CONFLICT(organization,name,id) DO UPDATE
             SET generation=excluded.generation, body=excluded.body",
            params![&self.organization, generation + 1, rows],
        );
        self.remote.batch(vec![advance, write]).await.map(drop)
    }

    /// Moves changes computed on older rows onto the current ones, unless others changed the same
    /// rows, or something the changed rows depend on is gone.
    pub(crate) fn rebase(&self, changes: Vec<Change>) -> Result<Option<Vec<Change>>> {
        let mut moved = Vec::with_capacity(changes.len());
        let mut added: HashMap<Rc<str>, i64> = HashMap::new();
        for mut change in changes {
            let current = self.rows.borrow().get(&change.row).cloned();
            if current != change.before {
                if change.before.is_some() {
                    return Ok(None);
                }
                // Two new rows took the same free place; the later one moves on.
                let (name, _) = &change.row;
                let table = self.table(name)?;
                let last = format!("SELECT coalesce(max(rowid),0) FROM {}", table.name);
                let last = integer(&self.database.query(&last, &[])?[0], 0)?;
                let id = added.entry(Rc::clone(name)).or_insert(last);
                *id += 1;
                change.row.1 = *id;
            }
            moved.push(change);
        }
        let rows = moved.iter().map(|change| {
            let (name, id) = &change.row;
            Ok((self.table(name)?, *id, change.after.clone()))
        });
        let rows = rows.collect::<Result<Vec<_>>>()?;
        let undo = moved.iter().map(|change| {
            let (name, id) = &change.row;
            let current = self.rows.borrow().get(&change.row).cloned();
            Ok((self.table(name)?, *id, current))
        });
        let undo = undo.collect::<Result<Vec<_>>>()?;
        // A duplicate of a unique value is refused here, a missing parent row below.
        if self.replace(&rows).is_err() {
            return Ok(None);
        }
        let broken = self.database.query("PRAGMA foreign_key_check", &[]);
        self.replace(&undo)?;
        Ok(broken?.is_empty().then_some(moved))
    }
}

fn tables(database: &LocalDatabase) -> Result<Vec<Table>> {
    let names =
        "SELECT name FROM sqlite_master WHERE type='table' AND name<>'host_schema' ORDER BY name";
    let names = database.query(names, &[])?;
    let table = |row: &Row| {
        let name = text(row, 0)?;
        let columns = database.query(&format!("PRAGMA table_info({name})"), &[])?;
        let columns = columns.iter().map(|column| text(column, 1));
        let columns = columns.collect::<Result<Vec<_>>>()?;
        Ok(Table {
            name: name.into(),
            columns: columns.join(","),
            slots: vec!["?"; columns.len()].join(","),
        })
    };
    names.iter().map(table).collect()
}

fn body(row: &Row) -> Result<Rc<str>> {
    let values: Vec<Value> = row
        .iter()
        .map(|value| match value {
            SqlValue::Null => Value::Null,
            SqlValue::Integer(value) => (*value).into(),
            SqlValue::Text(value) => value.as_str().into(),
        })
        .collect();
    Ok(serde_json::to_string(&values)?.into())
}

fn columns(body: &str) -> Result<Vec<SqlValue>> {
    let values: Vec<Value> = serde_json::from_str(body)?;
    let column = |value| match value {
        Value::Null => Ok(SqlValue::Null),
        Value::String(value) => Ok(SqlValue::Text(value)),
        Value::Number(value) if value.is_i64() => {
            Ok(SqlValue::Integer(value.as_i64().unwrap_or_default()))
        }
        _ => Err(Fault::internal(
            "A stored row has a column of another type.",
        )),
    };
    values.into_iter().map(column).collect()
}
