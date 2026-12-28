//! One organization's rows in memory, and their way to the shared database and back.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use serde_json::value::RawValue;
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue, integer, text};
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::js::hex;
use tenkacloud_core::members::HISTORY;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{fail, params};
use tenkacloud_sqlite::{LocalDatabase, Touched};

use crate::lease::Lease;
use crate::remote::{
    Answer, CLOSED, HOST_SCHEMA, INCOMPLETE, Remote, RemoteFault, Statement, VALUES,
};

/// How much is asked for at once. A server refuses to answer with more than 10 MB, and one row
/// can be several MB of a Battle's state.
const PART: i64 = 2 * 1024 * 1024;
/// How many rows one statement writes, with three values for each and two for all of them.
const ROWS: usize = (VALUES - 2) / 3;
const COMMIT_ATTEMPTS: usize = 3;
/// How many commits an organization remembers by name, the latest first. Whoever lost an answer
/// finds its own among them, unless it waited for so long that it cannot tell any more.
const REMEMBERED: i64 = 128;
/// Hexadecimal digits of a name.
const NAME: usize = 16;
/// How many deleted rows are worth forgetting.
pub const SWEEP: usize = 500;
/// How often a waiting request looks whether it may commit, and how long one that never comes back
/// can keep the others from it.
const TURN_MS: u64 = 3;
/// Whoever looked for so long ago at most still waits. Timers can be late.
const WAITING_MS: i64 = 4 * TURN_MS as i64;
const ABANDONED_MS: i64 = 10_000;

pub(crate) type RowId = (Rc<str>, i64);

/// One written row. `before` is what the writer saw, `after` what it left; `None` is no row.
#[derive(Debug, Clone)]
pub(crate) struct Change {
    pub row: RowId,
    pub before: Option<Rc<str>>,
    pub after: Option<Rc<str>>,
}

/// Why a commit did not happen.
#[derive(Clone)]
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

/// Nobody knows whether something was stored, and then nobody claims to.
fn undecided() -> Fault {
    refuse_as(
        503,
        "The database did not say whether this was stored. Review the current state before you repeat it.",
        "outcome_unknown",
    )
}

/// A row of the history to which somebody added what `after` has more than `before`, while others
/// made it `current`. Entries of the history never contradict each other.
fn joined(before: Option<&str>, after: &str, current: &str) -> Result<Option<Rc<str>>> {
    type Entries<'a> = (i64, Vec<&'a RawValue>);
    let known: Vec<&RawValue> = match before {
        Some(before) => serde_json::from_str::<Entries>(before)?.1,
        None => Vec::new(),
    };
    let (_, after) = serde_json::from_str::<Entries>(after)?;
    let (id, mut entries) = serde_json::from_str::<Entries>(current)?;
    let same = after.iter().zip(&known).all(|(a, b)| a.get() == b.get());
    if !same || after.len() < known.len() {
        return Ok(None);
    }
    entries.extend(&after[known.len()..]);
    Ok(Some(serde_json::to_string(&(id, entries))?.into()))
}

/// The last row that somebody knows, in the order of generations.
type Last = (i64, String, i64);

/// Who knows everything up to `generation` knows this row last.
fn known_up_to(generation: i64) -> Last {
    (generation + 1, String::new(), i64::MIN)
}

/// One answer to what changed.
struct Part {
    base: i64,
    generation: i64,
    holder: String,
    rows: Vec<(i64, String, i64, Option<Rc<str>>)>,
    /// Whether more may follow.
    full: bool,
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
    /// How many rows were deleted since this process knows the organization.
    deleted: Cell<usize>,
    /// Whether nobody serves the organization. Only who reads it as a whole goes on then.
    closed: Cell<bool>,
    reads_closed: Cell<bool>,
    platform: Rc<dyn Platform>,
    /// Since when somebody in this process has been committing. It spares competing with oneself;
    /// the generation is what keeps commits apart. Nobody is woken when it ends: where a process
    /// serves requests, none of them may depend on another, which can be dropped at any time.
    committing: Cell<Option<i64>>,
    /// When somebody last looked for that right in vain.
    waited: Cell<i64>,
    /// The group that whoever is committing still lets others join.
    gathering: RefCell<Option<Rc<Group>>>,
}

/// The right to commit; whoever holds it computes on the latest rows of this process.
pub(crate) struct Turn<'a> {
    replica: &'a Replica,
    since: i64,
    /// Others in this process wait for it as well.
    contended: bool,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let committing = &self.replica.committing;
        if committing.get() == Some(self.since) {
            committing.set(None);
            self.replica.gathering.take();
        }
    }
}

/// Requests of one process that become durable together or not at all: each computes on what
/// those before it changed. Without this, every one of many simultaneous writers would wait for
/// an answer of the database to each writer before it.
pub(crate) struct Group {
    generation: i64,
    writer: String,
    since: i64,
    changes: RefCell<Vec<Change>>,
    outcome: RefCell<Option<Result<(), Rejected>>>,
}

impl Group {
    /// What the next member computes on, beyond the committed rows.
    pub(crate) fn changes(&self) -> Vec<Change> {
        self.changes.borrow().clone()
    }
    pub(crate) fn add(&self, changes: Vec<Change>) {
        self.changes.replace(changes);
    }
}

pub(crate) enum Place<'a> {
    /// The first member commits for all.
    First(Rc<Group>, Turn<'a>),
    Later(Rc<Group>),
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
            deleted: Cell::default(),
            closed: Cell::new(false),
            reads_closed: Cell::new(false),
            platform,
            committing: Cell::default(),
            waited: Cell::default(),
            gathering: RefCell::default(),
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
    pub fn generation(&self) -> i64 {
        self.generation.get()
    }
    pub(crate) fn now(&self) -> i64 {
        self.platform.now()
    }
    /// From now on a closed organization can be read as well.
    pub(crate) fn read_closed(&self) {
        self.reads_closed.set(true);
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.get()
    }
    pub(crate) fn sorted_rows(&self) -> BTreeMap<RowId, Rc<str>> {
        let rows = self.rows.borrow();
        rows.iter()
            .map(|((table, id), columns)| ((Rc::clone(table), *id), Rc::clone(columns)))
            .collect()
    }
    /// Puts a row into this process only.
    pub(crate) fn load_row(&self, table: &str, id: i64, columns: &str) -> Result<()> {
        self.adopt(&[(self.table(table)?, id, Some(columns.into()))])
    }
    /// Refuses rows that require others which are not there.
    pub(crate) fn check(&self) -> Result<()> {
        let broken = self.database.query("PRAGMA foreign_key_check", &[])?;
        if !broken.is_empty() {
            fail!("Some rows refer to others that are missing.");
        }
        Ok(())
    }
    pub(crate) async fn commit_turn(&self) -> Turn<'_> {
        loop {
            if let Some(turn) = self.try_turn() {
                return turn;
            }
            self.platform.sleep(TURN_MS).await;
        }
    }
    fn try_turn(&self) -> Option<Turn<'_>> {
        let now = self.platform.now();
        let since = self.committing.get();
        if since.is_some_and(|since| now - since < ABANDONED_MS) {
            self.waited.set(now);
            return None;
        }
        self.committing.set(Some(now));
        self.gathering.take();
        Some(Turn {
            replica: self,
            since: now,
            contended: now - self.waited.get() <= WAITING_MS,
        })
    }
    /// A place in the next commit of requests, or `alone` in one. Until its next `await` nobody
    /// else gets one.
    pub(crate) async fn place(&self, alone: bool) -> Place<'_> {
        loop {
            if let Some(group) = &*self.gathering.borrow()
                && !alone
                && group.generation == self.generation()
            {
                return Place::Later(Rc::clone(group));
            }
            if let Some(turn) = self.try_turn() {
                let group = Rc::new(Group {
                    generation: self.generation(),
                    writer: self.draw_name(),
                    since: turn.since,
                    changes: RefCell::default(),
                    outcome: RefCell::default(),
                });
                if !alone {
                    self.gathering.replace(Some(Rc::clone(&group)));
                }
                return Place::First(group, turn);
            }
            self.platform.sleep(TURN_MS).await;
        }
    }
    /// Commits what the members changed.
    pub(crate) async fn commit_group(
        &self,
        group: &Group,
        turn: Turn<'_>,
        lease: Option<&Lease>,
    ) -> Result<(), Rejected> {
        // Whoever else waits looks again within a turn's time. Alone, a large process would hardly
        // ever be the first of several to commit, and each time for one request only.
        if turn.contended && lease.is_none() {
            self.platform.sleep(TURN_MS + 1).await;
        }
        let changes = self.close(group);
        let generation = group.generation;
        let outcome = if changes.is_empty() {
            Ok(())
        } else if self.generation() == generation {
            self.write_all(&changes, generation, &group.writer, lease, false)
                .await
        } else {
            Err(Rejected::Outdated)
        };
        group.outcome.replace(Some(outcome.clone()));
        outcome
    }
    /// Nobody joins any more; what was changed until then is what gets written.
    fn close(&self, group: &Group) -> Vec<Change> {
        let mut gathering = self.gathering.borrow_mut();
        if gathering
            .as_deref()
            .is_some_and(|open| std::ptr::eq(open, group))
        {
            *gathering = None;
        }
        group.changes()
    }
    /// What became of the group. Should the first member never come back, others finish its work.
    pub(crate) async fn outcome(&self, group: &Group) -> Result<(), Rejected> {
        loop {
            if let Some(outcome) = &*group.outcome.borrow() {
                return outcome.clone();
            }
            let now = self.platform.now();
            if now - group.since >= ABANDONED_MS {
                break;
            }
            // If the group is refused, all of it looks for a turn again.
            self.waited.set(now);
            self.platform.sleep(TURN_MS).await;
        }
        let changes = self.close(group);
        let (generation, writer) = (group.generation, &group.writer);
        let outcome = self
            .write_all(&changes, generation, writer, None, true)
            .await;
        group.outcome.replace(Some(outcome.clone()));
        outcome
    }
    /// A name that recognizes one commit, or one lease, again.
    pub fn draw_name(&self) -> String {
        let mut bytes = [0; NAME / 2];
        self.platform.random(&mut bytes);
        hex(&bytes)
    }
    /// Everything committed before this call is in memory afterwards.
    pub async fn pull(&self) -> Result<()> {
        self.refresh().await.map(drop)
    }

    /// [`Replica::pull`], and who holds the lease.
    async fn refresh(&self) -> Result<String> {
        self.refresh_from(self.generation(), Answer::new()).await
    }

    /// [`Replica::refresh`], where `answer` may already say what changed after `since`.
    async fn refresh_from(&self, since: i64, answer: Answer) -> Result<String> {
        let mut holder = self.catch_up(since, answer).await?;
        loop {
            if let Some(holder) = holder {
                return Ok(holder);
            }
            holder = self.catch_up(self.generation(), Answer::new()).await?;
        }
    }

    /// None if what this process knew no longer counted.
    async fn catch_up(&self, since: i64, mut answer: Answer) -> Result<Option<String>> {
        let mut base = None;
        let mut rows = HashMap::new();
        // Whoever knows nothing yet need not hear of what is gone.
        let mut known = if since == 0 { i64::MAX } else { since };
        let mut last = known_up_to(since);
        // A server only sends answers of a limited size. What changes between two parts gets a
        // later generation and so comes again: after the last part, all of it is as of then.
        let (latest, holder) = loop {
            if answer.is_empty() {
                answer = self.remote.batch(self.changed(&last, known)).await?;
            }
            let part = self.part(std::mem::take(&mut answer))?;
            if *base.get_or_insert(part.base) != part.base {
                return Ok(None);
            }
            if since > 0 && since < part.base {
                if self.generation() == since {
                    self.forget()?;
                }
                return Ok(None);
            }
            known = known.min(part.generation);
            let full = part.full;
            for (generation, name, id, body) in part.rows {
                last = (generation, name.clone(), id);
                rows.insert((name, id), body);
            }
            if !full {
                break (part.generation, part.holder);
            }
        };
        // Others in this process may have learned more while the answer was on its way.
        if self.generation() < since {
            return Ok(None);
        }
        if latest <= self.generation() {
            return Ok(Some(holder));
        }
        let rows = rows
            .into_iter()
            .map(|((name, id), body)| Ok((self.table(&name)?, id, body)));
        self.adopt(&rows.collect::<Result<Vec<_>>>()?)?;
        self.generation.set(latest);
        Ok(Some(holder))
    }

    /// Knows nothing any more, like a new process.
    fn forget(&self) -> Result<()> {
        let known = self.sorted_rows();
        let gone = known
            .keys()
            .map(|(name, id)| Ok((self.table(name)?, *id, None)));
        self.adopt(&gone.collect::<Result<Vec<_>>>()?)?;
        self.generation.set(0);
        self.deleted.set(0);
        Ok(())
    }

    /// The database remembers every deleted row, so that whoever still knows it hears of that.
    /// Once these are many, it forgets them, and whoever is behind starts over.
    pub async fn sweep(&self) -> Result<()> {
        if self.deleted.get() < SWEEP {
            return Ok(());
        }
        let base = "UPDATE tenkacloud_organizations SET base=generation WHERE id=?";
        let rows = "DELETE FROM tenkacloud_rows WHERE organization=? AND body IS NULL";
        let organization = params![&self.organization];
        let sweep = [base, rows].map(|sql| Statement::new(sql, organization));
        self.remote.batch(sweep.into()).await?;
        self.deleted.set(0);
        Ok(())
    }

    /// The rows after `last`, up to about [`PART`] bytes. Deleted ones only count if they were
    /// deleted after `known`.
    fn changed(&self, last: &Last, known: i64) -> Vec<Statement> {
        let current = Statement::new(
            "SELECT generation,schema,holder,base FROM tenkacloud_organizations WHERE id=?",
            params![&self.organization],
        );
        let (generation, name, id) = last;
        let rows = Statement::new(
            "SELECT name,id,body,generation,until FROM (
               SELECT name,id,body,generation,ifnull(length(CAST(body AS BLOB)),0) AS own,
                 sum(ifnull(length(CAST(body AS BLOB)),0)) OVER (
                   ORDER BY generation,name,id ROWS UNBOUNDED PRECEDING) AS until
               FROM tenkacloud_rows
               WHERE organization=? AND (generation,name,id)>(?,?,?)
                 AND (body IS NOT NULL OR generation>?))
             WHERE until-own<? ORDER BY generation,name,id",
            params![&self.organization, *generation, name, *id, known, PART],
        );
        vec![current, rows]
    }

    /// What the database answered to [`Replica::changed`].
    fn part(&self, answer: Answer) -> Result<Part> {
        let mut answer = answer.into_iter();
        let organization = answer.next().unwrap_or_default();
        let Some(organization) = organization.first() else {
            return Err(refuse_as(
                404,
                "Unknown organization.",
                "unknown_organization",
            ));
        };
        match integer(organization, 1)? {
            HOST_SCHEMA => self.closed.set(false),
            CLOSED if self.reads_closed.get() => self.closed.set(true),
            CLOSED | INCOMPLETE => {
                return Err(refuse_as(
                    503,
                    "This organization is closed. The operator of the service can say why.",
                    "organization_closed",
                ));
            }
            _ => fail!("The organization's rows belong to another version of the host."),
        }
        let rows = answer.next().unwrap_or_default();
        let full = match rows.last() {
            Some(last) => integer(last, 4)? >= PART,
            None => false,
        };
        let rows = rows.iter().map(|row| {
            let body = match row.get(2) {
                Some(SqlValue::Null) => None,
                _ => Some(Rc::from(text(row, 2)?)),
            };
            let name = text(row, 0)?.to_owned();
            Ok((integer(row, 3)?, name, integer(row, 1)?, body))
        });
        Ok(Part {
            base: integer(organization, 3)?,
            generation: integer(organization, 0)?,
            holder: text(organization, 2)?.to_owned(),
            rows: rows.collect::<Result<_>>()?,
            full,
        })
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
                None => {
                    self.deleted.set(self.deleted.get() + 1);
                    rows.remove(&row)
                }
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

    /// Lets the next section see changes that are not durable yet.
    pub(crate) fn lay_over(&self, changes: &[Change]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let rows = changes.iter().map(|change| {
            let (name, id) = &change.row;
            Ok((self.table(name)?, *id, change.after.clone()))
        });
        self.replace(&rows.collect::<Result<Vec<_>>>()?)
    }

    /// What a section of work wrote, together with what was laid `under` it. The database in
    /// memory returns to the committed rows, so no other work ever sees a change that is not
    /// durable yet.
    pub(crate) fn take_changes(&self, under: &[Change]) -> Result<Vec<Change>> {
        let mut changes = Vec::new();
        let mut undo = Vec::new();
        let mut touched = self.touched.take();
        touched.extend(under.iter().map(|change| {
            let (name, id) = &change.row;
            (name.to_string(), *id)
        }));
        for (name, id) in touched {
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
        if self.generation() != generation {
            return Err(Rejected::Outdated);
        }
        self.fits(changes)?;
        let writer = &self.draw_name();
        self.write_all(changes, generation, writer, lease, false)
            .await
    }

    /// `repeated` if somebody else may already have written the same as `writer`.
    async fn write_all(
        &self,
        changes: &[Change],
        generation: i64,
        writer: &str,
        lease: Option<&Lease>,
        repeated: bool,
    ) -> Result<(), Rejected> {
        let mut doubtful = repeated;
        for _ in 0..COMMIT_ATTEMPTS {
            match self.write(changes, generation, writer, lease).await {
                Ok(()) => {
                    if self.generation() == generation {
                        let rows = changes.iter().map(|change| {
                            let (name, id) = &change.row;
                            Ok((self.table(name)?, *id, change.after.clone()))
                        });
                        self.adopt(&rows.collect::<Result<Vec<_>>>()?)?;
                        self.generation.set(generation + 1);
                    }
                    return Ok(());
                }
                Err(RemoteFault::Refused(..))
                    if doubtful && self.remembered(generation, writer).await? =>
                {
                    // An attempt whose answer was lost did it, and others have gone on since.
                    self.refresh().await?;
                    return Ok(());
                }
                Err(RemoteFault::Refused(refused, latest)) => {
                    // The only constraint such a batch can break is that of the generation.
                    let holder = self.refresh_from(generation, latest).await?;
                    let lost = lease.is_some_and(|lease| *lease.holder != *holder);
                    return Err(if lost {
                        Rejected::Failed(outdated())
                    } else if self.generation() == generation {
                        RemoteFault::Refused(refused, Answer::new()).into()
                    } else {
                        Rejected::Outdated
                    });
                }
                Err(RemoteFault::Unknown(_)) => doubtful = true,
            }
        }
        Err(undecided().into())
    }

    /// Whether the commit `writer`, computed on `generation`, was kept.
    async fn remembered(&self, generation: i64, writer: &str) -> Result<bool> {
        let statement = Statement::new(
            "SELECT generation,instr(writers,?)>0 FROM tenkacloud_organizations WHERE id=?",
            params![writer, &self.organization],
        );
        let answer = self.remote.batch(vec![statement]).await;
        let answer = answer.map_err(|_| undecided())?;
        let Some(organization) = answer.iter().flatten().next() else {
            return Ok(false);
        };
        let kept = integer(organization, 1)? != 0;
        if !kept && integer(organization, 0)? - generation > REMEMBERED {
            return Err(undecided());
        }
        Ok(kept)
    }

    async fn write(
        &self,
        changes: &[Change],
        generation: i64,
        writer: &str,
        lease: Option<&Lease>,
    ) -> Result<(), RemoteFault> {
        let holder = lease.map_or(SqlValue::Null, |lease| (&*lease.holder).into());
        // Whatever was written may be work to look at.
        let advance = Statement::new(
            "UPDATE tenkacloud_organizations
             SET generation=CASE WHEN (generation=? OR (generation=? AND instr(writers,?)=1))
                   AND coalesce(?=holder,1) THEN ? END,
                 writers=CASE WHEN instr(writers,?)=1 THEN writers
                   ELSE substr(?||' '||writers,1,?) END,
                 due=0 WHERE id=? RETURNING generation",
            params![
                generation,
                generation + 1,
                writer,
                holder,
                generation + 1,
                writer,
                writer,
                REMEMBERED * (NAME as i64 + 1),
                &self.organization
            ],
        );
        let mut statements = vec![advance];
        for changes in changes.chunks(ROWS) {
            let slots = vec!["(?,?,?)"; changes.len()].join(",");
            let write = format!(
                "WITH new(name,id,body) AS (VALUES{slots})
                 INSERT INTO tenkacloud_rows(organization,name,id,generation,body)
                 SELECT ?,name,id,?,body FROM new WHERE true
                 ON CONFLICT(organization,name,id) DO UPDATE
                 SET generation=excluded.generation, body=excluded.body"
            );
            let mut values = Vec::with_capacity(3 * changes.len() + 2);
            for change in changes {
                let (name, id) = &change.row;
                let body = change.after.as_deref();
                let body = body.map_or(SqlValue::Null, SqlValue::from);
                values.extend([(&**name).into(), (*id).into(), body]);
            }
            values.extend_from_slice(params![&self.organization, generation + 1]);
            statements.push(Statement { sql: write, values });
        }
        // Who comes too late needs what came first.
        let latest = self.changed(&known_up_to(generation), generation);
        self.remote.batch_or(statements, latest).await.map(drop)
    }

    /// Whether the shared database can keep every row.
    pub(crate) fn fits(&self, changes: &[Change]) -> Result<()> {
        let largest = self.remote.largest();
        let bodies = changes.iter().filter_map(|change| change.after.as_ref());
        if bodies.into_iter().any(|body| body.len() > largest) {
            // The request is fine; what it would lead to is more than the database can keep.
            return Err(refuse_as(
                507,
                "The result is larger than this service can store. Nothing was changed.",
                "state_over_budget",
            ));
        }
        Ok(())
    }

    /// Moves changes computed on older rows onto the current ones, unless others changed the same
    /// rows, or something the changed rows depend on is gone.
    pub(crate) fn rebase(&self, changes: Vec<Change>) -> Result<Option<Vec<Change>>> {
        let mut moved = Vec::with_capacity(changes.len());
        let mut added: HashMap<Rc<str>, i64> = HashMap::new();
        for mut change in changes {
            let current = self.rows.borrow().get(&change.row).cloned();
            if current != change.before && *change.row.0 == *HISTORY {
                change.after = match (&change.after, &current) {
                    (Some(after), Some(current)) => {
                        let joined = joined(change.before.as_deref(), after, current)?;
                        if joined.is_none() {
                            return Ok(None);
                        }
                        joined
                    }
                    // Both dropped the oldest entries.
                    (None, None) => None,
                    _ => return Ok(None),
                };
                change.before = current;
            } else if current != change.before {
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

/// No column is JSON to the database, but most text is: an object or array stands in the row as it
/// is, because as a string of its own it would grow with every quote in it.
fn body(row: &Row) -> Result<Rc<str>> {
    let mut body = String::from("[");
    for value in row {
        if body.len() > 1 {
            body.push(',');
        }
        match value {
            SqlValue::Null => body.push_str("null"),
            SqlValue::Integer(value) => body.push_str(&value.to_string()),
            SqlValue::Text(value) if embeddable(value) => body.push_str(value),
            SqlValue::Text(value) => body.push_str(&serde_json::to_string(value)?),
        }
    }
    body.push(']');
    Ok(body.into())
}

fn embeddable(text: &str) -> bool {
    text.starts_with(['{', '['])
        && serde_json::from_str::<&RawValue>(text).is_ok_and(|raw| raw.get().len() == text.len())
}

pub(crate) fn columns(body: &str) -> Result<Vec<SqlValue>> {
    let values: Vec<&RawValue> = serde_json::from_str(body)?;
    let column = |value: &RawValue| {
        let raw = value.get();
        Ok(match raw.as_bytes().first() {
            Some(b'n') => SqlValue::Null,
            Some(b'{' | b'[') => raw.into(),
            Some(b'"') => serde_json::from_str::<String>(raw)?.into(),
            _ => serde_json::from_str::<i64>(raw)?.into(),
        })
    };
    values.into_iter().map(column).collect()
}
