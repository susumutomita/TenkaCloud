//! Durable host state. One exclusive connection: two host processes must not independently award
//! one submission. Table shapes and row bodies are those of host schema version 5.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::auth::Sealer;
use crate::db::{Row, SqlDatabase, SqlValue, integer, text};
use crate::engine::NetworkRetention;
use crate::error::{Fault, Result, refuse};
use crate::js::{same_digest, sha256_hex, whole_characters};
use crate::members::{MemberId, is_member_session};
use crate::model::{
    CompetitorAccount, DivisionActor, EventStatus, HostedEvent, Job, JobStatus, SimulatorAuthority,
    Team, UptimeObservation, UptimeOverride, UptimeState, checked_authority,
};
use crate::pinned::Definition;
use crate::{bail, fail, params};

const TEAM_KEYS: &[u8] = b"TenkaCloud team keys v1";

/// Durable proof that a session was checked. Only [`HostStore::authenticate_admin`] mints one.
#[derive(Debug, Clone, Copy)]
pub struct OrganizerPrincipal {
    role: OrganizerRole,
    /// None for whoever holds the console key.
    member: Option<MemberId>,
}

impl OrganizerPrincipal {
    pub fn role(self) -> OrganizerRole {
        self.role
    }
    pub fn member(self) -> Option<MemberId> {
        self.member
    }
    /// Browser and Local MCP sessions are both issued for the console key. A member of an
    /// organization signs in with its identity provider.
    pub fn auth_method(self) -> &'static str {
        match self.member {
            Some(_) => "oidc",
            None => "host-key",
        }
    }
    /// Server-owned role on an issued session; browser JWT claims are never authority.
    pub fn require(self, permission: OrganizerPermission) -> Result<()> {
        use OrganizerPermission as P;
        let allowed = match self.role {
            OrganizerRole::Admin => true,
            OrganizerRole::Operator => {
                matches!(permission, P::Read | P::RunEvents | P::RevealTeamKeys)
            }
            OrganizerRole::Viewer => permission == P::Read,
        };
        if allowed {
            Ok(())
        } else {
            Err(refuse(
                403,
                "Organizer role does not permit this operation.",
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrganizerRole {
    Admin,
    Operator,
    Viewer,
}

impl OrganizerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "Admin",
            Self::Operator => "Operator",
            Self::Viewer => "Viewer",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrganizerPermission {
    Read,
    RunEvents,
    ManageConnections,
    RevealTeamKeys,
    /// Who else organizes, and how everybody signs in.
    ManageMembers,
}

/// Enough for all teams of an event, each with a connection of its own.
pub(crate) const MAX_TEAM_CONNECTIONS: i64 = 99;

fn connection_key(provider: &str, slug: &str) -> String {
    format!("cloud_connection:{provider}:{slug}")
}

/// Legacy unbound registrations retain their original 12-digit primary keys.
pub fn competitor_account_key(
    account_id: &str,
    binding: Option<&SimulatorAuthority>,
) -> Result<String> {
    Ok(checked_authority(binding)?.map_or_else(
        || account_id.to_owned(),
        |valid| {
            format!(
                "sim:{}:{}:{account_id}",
                valid.authority_id, valid.generation
            )
        },
    ))
}

/// How exactly a session's last use is known.
const SEEN_EVERY_MS: i64 = 60_000;

struct OrganizerKey {
    hash: String,
    version: i64,
}

/// A replayable answer to one idempotent participant request.
#[derive(Debug, Clone)]
pub struct Receipt {
    pub status: u16,
    pub body: Map<String, Value>,
}

pub struct HostStore {
    pub database: Rc<dyn SqlDatabase>,
    closed: Cell<bool>,
    depth: Cell<u32>,
    startup: RefCell<Option<crate::rules::local::Opening>>,
    /// Definitions by reference, where rows only refer to them.
    pinned: Option<RefCell<HashMap<String, Definition>>>,
    /// Seals the keys of teams, where others keep the rows.
    keys: Option<Sealer>,
}

/// Everything that signs somebody in for this team.
fn keys_of(team: &mut Team) -> impl Iterator<Item = &mut String> {
    [Some(&mut team.login_key), team.agent_key.as_mut()]
        .into_iter()
        .flatten()
}

/// A row that holds definitions.
trait Pinning: Clone + Serialize + DeserializeOwned {
    fn definitions(&mut self) -> impl Iterator<Item = &mut Definition>;
}

impl Pinning for HostedEvent {
    fn definitions(&mut self) -> impl Iterator<Item = &mut Definition> {
        self.problems
            .iter_mut()
            .map(|problem| &mut problem.definition)
    }
}

impl Pinning for Job {
    fn definitions(&mut self) -> impl Iterator<Item = &mut Definition> {
        std::iter::once(&mut self.definition)
    }
}

pub(crate) fn parse<T: DeserializeOwned>(row: &Row) -> Result<T> {
    decode(text(row, 0)?)
}

/// Reads what this host stored, or an earlier release of it that could cut a message in the middle
/// of a character.
pub(crate) fn decode<T: DeserializeOwned>(stored: &str) -> Result<T> {
    serde_json::from_str(stored).or_else(|refused| match whole_characters(stored) {
        Some(whole) => Ok(serde_json::from_str(&whole)?),
        None => Err(refused.into()),
    })
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

impl HostStore {
    pub fn open(database: Rc<dyn SqlDatabase>) -> Result<Self> {
        Self::open_with(database, None)
    }
    /// For rows that travel: an event and each of its environments refer to one row with their
    /// definition instead of all having a copy of it, and the keys of teams are sealed with one
    /// derived from `master_key`. Not the format of a host's own file.
    pub fn open_referring(database: Rc<dyn SqlDatabase>, master_key: &str) -> Result<Self> {
        let keys = Sealer::new(master_key, TEAM_KEYS)?;
        let store = Self::open_with(database, Some((RefCell::default(), keys)))?;
        store.database.exec(
            "CREATE TABLE host_definitions(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;",
        )?;
        store.database.exec(include_str!("sql/members.sql"))?;
        Ok(store)
    }
    fn open_with(
        database: Rc<dyn SqlDatabase>,
        shared: Option<(RefCell<HashMap<String, Definition>>, Sealer)>,
    ) -> Result<Self> {
        let (pinned, keys) = shared.unzip();
        let store = Self {
            database,
            closed: Cell::new(false),
            depth: Cell::new(0),
            startup: RefCell::default(),
            pinned,
            keys,
        };
        store.database.exec(
            "PRAGMA busy_timeout=1000; PRAGMA foreign_keys=ON; PRAGMA locking_mode=EXCLUSIVE; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        store.database.exec("BEGIN EXCLUSIVE")?;
        match store.migrate() {
            Ok(()) => store.database.exec("COMMIT")?,
            Err(error) => {
                store.database.exec("ROLLBACK")?;
                return Err(error);
            }
        }
        Ok(store)
    }

    pub(crate) fn first(&self, sql: &str, values: &[SqlValue]) -> Result<Option<Row>> {
        Ok(self.database.query(sql, values)?.into_iter().next())
    }
    pub(crate) fn run(&self, sql: &str, values: &[SqlValue]) -> Result<()> {
        self.database.query(sql, values).map(|_| ())
    }
    pub(crate) fn bodies<T: DeserializeOwned>(
        &self,
        sql: &str,
        values: &[SqlValue],
    ) -> Result<Vec<T>> {
        self.database
            .query(sql, values)?
            .iter()
            .map(parse)
            .collect()
    }
    fn pinning<T: Pinning>(&self, sql: &str, values: &[SqlValue]) -> Result<Vec<T>> {
        let mut found: Vec<T> = self.bodies(sql, values)?;
        if let Some(pinned) = &self.pinned {
            for definition in found.iter_mut().flat_map(T::definitions) {
                *definition = self.resolved(definition, &mut pinned.borrow_mut())?;
            }
        }
        Ok(found)
    }
    fn resolved(
        &self,
        reference: &str,
        pinned: &mut HashMap<String, Definition>,
    ) -> Result<Definition> {
        if let Some(definition) = pinned.get(reference) {
            return Ok(definition.clone());
        }
        let select = "SELECT body FROM host_definitions WHERE id=?";
        let Some(row) = self.first(select, params![reference])? else {
            fail!("The definition of a problem is missing.");
        };
        let definition = Definition::from(text(&row, 0)?);
        pinned.insert(reference.to_owned(), definition.clone());
        Ok(definition)
    }
    fn encode_pinning<T: Pinning>(&self, value: &T) -> Result<String> {
        if self.pinned.is_none() {
            return encode(value);
        }
        let mut value = value.clone();
        for definition in value.definitions() {
            let reference = format!("sha256:{}", definition.digest());
            let known = "SELECT 1 FROM host_definitions WHERE id=?";
            if self.first(known, params![&reference])?.is_none() {
                self.run(
                    "INSERT INTO host_definitions(id,body) VALUES (?,?)",
                    params![&reference, &**definition],
                )?;
            }
            *definition = reference.into();
        }
        encode(&value)
    }
    /// Whether these are the rows of one organization among others.
    pub(crate) fn refers(&self) -> bool {
        self.pinned.is_some()
    }
    pub(crate) fn count(&self, table: &str) -> Result<i64> {
        let row = self.first(&format!("SELECT count(*) AS count FROM {table}"), &[])?;
        integer(&row.unwrap_or_default(), 0)
    }

    fn migrate(&self) -> Result<()> {
        let database = &self.database;
        let present = self
            .first(
                "SELECT name FROM sqlite_master WHERE name='host_schema'",
                &[],
            )?
            .is_some();
        if present {
            let versions = database.query("SELECT version FROM host_schema", &[])?;
            let supported = versions.len() == 1 && (1..=5).contains(&integer(&versions[0], 0)?);
            if !supported {
                fail!("Unsupported local-host database schema.");
            }
        }
        database.exec(include_str!("sql/base.sql"))?;
        let version = self
            .first("SELECT version FROM host_schema", &[])?
            .map(|row| integer(&row, 0))
            .transpose()?
            .unwrap_or(0);
        let old_identity_shape = self.legacy_organizer_identity(version, present)?;
        if version < 4 {
            // Revoke prior short-lived sessions while keeping all durable records. The identity
            // shape is inspected for every prior version, including a v2 database.
            database.exec("DROP TABLE IF EXISTS host_sessions;")?;
            if old_identity_shape {
                database.exec(
                    "ALTER TABLE host_organizer_identities RENAME TO host_organizer_identities_legacy;",
                )?;
            }
        }
        if version == 4 {
            database.exec("ALTER TABLE host_sessions RENAME TO host_sessions_v4;")?;
        }
        database.exec(include_str!("sql/identity.sql"))?;
        if old_identity_shape {
            self.run(
                "INSERT INTO host_organizer_identities(id,provider,issuer,subject,user_id)
                 SELECT lower(hex(randomblob(16))), 'local-password',
                        CASE WHEN issuer='local' THEN 'local-host' ELSE issuer END,
                        subject, user_id FROM host_organizer_identities_legacy",
                &[],
            )?;
            if self.count("host_organizer_identities")?
                != self.count("host_organizer_identities_legacy")?
            {
                fail!("Organizer identity migration lost records.");
            }
            database.exec("DROP TABLE host_organizer_identities_legacy;")?;
        }
        if version == 4 {
            self.run(
                "INSERT INTO host_sessions SELECT * FROM host_sessions_v4",
                &[],
            )?;
            if self.count("host_sessions")? != self.count("host_sessions_v4")? {
                fail!("Organizer session migration lost records.");
            }
            database.exec("DROP TABLE host_sessions_v4")?;
        }
        if version < 5 {
            database.exec("UPDATE host_schema SET version=5;")?;
        }
        Ok(())
    }

    fn legacy_organizer_identity(&self, version: i64, existing: bool) -> Result<bool> {
        let table = self.first(
            "SELECT name FROM sqlite_master WHERE name='host_organizer_identities'",
            &[],
        )?;
        if table.is_none() {
            if version == 3 || (existing && version >= 4) {
                fail!("Unsupported organizer identity schema.");
            }
            return Ok(false);
        }
        let rows = self
            .database
            .query("PRAGMA table_info(host_organizer_identities)", &[])?;
        let columns = rows
            .iter()
            .map(|row| text(row, 1))
            .collect::<Result<Vec<_>>>()?;
        let provider = columns.contains(&"provider");
        let required: &[&str] = if provider {
            &["id", "provider", "issuer", "subject", "user_id"]
        } else {
            &["issuer", "subject", "user_id"]
        };
        if !required.iter().all(|name| columns.contains(name)) || (version >= 4 && !provider) {
            fail!("Unsupported organizer identity schema.");
        }
        Ok(!provider)
    }

    pub fn closed(&self) -> bool {
        self.closed.get()
    }

    /// Everything inside commits or rolls back together; calls nest.
    pub fn transaction<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let depth = self.depth.get();
        let begin = if depth == 0 {
            "BEGIN IMMEDIATE".to_owned()
        } else {
            format!("SAVEPOINT host_tx_{depth}")
        };
        self.database.exec(&begin)?;
        self.depth.set(depth + 1);
        let result = operation().and_then(|value| {
            let commit = if depth == 0 {
                "COMMIT".to_owned()
            } else {
                format!("RELEASE SAVEPOINT host_tx_{depth}")
            };
            self.database.exec(&commit).map(|()| value)
        });
        self.depth.set(depth);
        if result.is_err() {
            if depth == 0 {
                self.database.exec("ROLLBACK")?;
            } else {
                self.database
                    .exec(&format!("ROLLBACK TO SAVEPOINT host_tx_{depth}"))?;
                self.database
                    .exec(&format!("RELEASE SAVEPOINT host_tx_{depth}"))?;
            }
        }
        result
    }

    pub fn coordination(&self, event_id: &str, problem_id: &str) -> Result<Option<String>> {
        self.first(
            "SELECT body FROM host_coordination WHERE event_id=? AND problem_id=?",
            params![event_id, problem_id],
        )?
        .map(|row| text(&row, 0).map(str::to_owned))
        .transpose()
    }
    pub fn delete_coordination(&self, event_id: &str, problem_id: &str) -> Result<()> {
        self.run(
            "DELETE FROM host_coordination WHERE event_id=? AND problem_id=?",
            params![event_id, problem_id],
        )
    }
    pub fn put_coordination(&self, event_id: &str, problem_id: &str, body: &str) -> Result<()> {
        self.run(
            "INSERT INTO host_coordination(event_id,problem_id,body) VALUES (?,?,?) ON CONFLICT(event_id,problem_id) DO UPDATE SET body=excluded.body",
            params![event_id, problem_id, body],
        )
    }

    pub fn events(&self) -> Result<Vec<HostedEvent>> {
        self.pinning("SELECT body FROM host_events ORDER BY rowid DESC", &[])
    }
    /// The events that are being prepared or can be played, or whose time says that they are to be
    /// removed.
    pub fn open_events(&self) -> Result<Vec<HostedEvent>> {
        self.pinning(
            "SELECT body FROM host_events WHERE json_extract(body,'$.status') IN ('DEPLOYING','READY')
               OR (json_extract(body,'$.status')='DRAFT'
                 AND (json_extract(body,'$.deployAt') OR json_extract(body,'$.awaitsTeams')))
               OR (json_extract(body,'$.status')='ENDED' AND json_extract(body,'$.teardownAt'))
               OR (json_extract(body,'$.status')='TEARDOWN' AND json_extract(body,'$.teardownAt')
                 AND (json_extract(body,'$.scheduleError') IS NOT NULL OR EXISTS (
                   SELECT 1 FROM host_jobs WHERE event_id=host_events.id
                     AND json_extract(host_jobs.body,'$.status')='FAILED')))
             ORDER BY rowid",
            &[],
        )
    }
    pub fn event(&self, id: &str) -> Result<HostedEvent> {
        self.pinning("SELECT body FROM host_events WHERE id=?", params![id])?
            .pop()
            .ok_or_else(|| refuse(404, "Event not found."))
    }
    pub fn put_event(&self, event: &HostedEvent) -> Result<()> {
        self.run(
            "INSERT INTO host_events(id,body) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![&event.event_id, self.encode_pinning(event)?],
        )
    }

    /// Removes an event whose environments are gone, with everything that was recorded of it.
    pub(crate) fn forget_event(&self, id: &str) -> Result<()> {
        // What refers to a row goes before it.
        for table in [
            "host_requests",
            "host_agent_keys",
            "host_division_instructions",
        ] {
            let teams = "team_id IN (SELECT id FROM host_teams WHERE event_id=?)";
            self.run(&format!("DELETE FROM {table} WHERE {teams}"), params![id])?;
        }
        for table in [
            "host_problem_completions",
            "host_notifications",
            "host_uptime_state",
            "host_uptime_endpoints",
            "host_uptime_observations",
            "host_coordination",
            "host_jobs",
            "host_teams",
        ] {
            let of_event = format!("DELETE FROM {table} WHERE event_id=?");
            self.run(&of_event, params![id])?;
        }
        self.run("DELETE FROM host_events WHERE id=?", params![id])
    }

    pub fn teams(&self, event_id: &str) -> Result<Vec<Team>> {
        let teams = self.bodies(
            "SELECT body FROM host_teams WHERE event_id=? ORDER BY rowid",
            params![event_id],
        )?;
        teams.into_iter().map(|team| self.unsealed(team)).collect()
    }
    pub fn team(&self, id: &str) -> Result<Team> {
        self.first("SELECT body FROM host_teams WHERE id=?", params![id])?
            .map(|row| self.unsealed(parse(&row)?))
            .ok_or_else(|| refuse(404, "Team not found."))?
    }
    pub fn authenticate_team(&self, key: &str) -> Result<Team> {
        self.first(
            "SELECT body FROM host_teams WHERE login_hash=?",
            params![sha256_hex(key)],
        )?
        .map(|row| self.unsealed(parse(&row)?))
        .ok_or_else(|| refuse(401, "Invalid team login key."))?
    }
    /// Which credential of which team this is; only the participant entry accepts an agent key.
    pub fn authenticate_actor(&self, key: &str) -> Result<(Team, DivisionActor)> {
        let row = self.first(
            "SELECT t.body FROM host_agent_keys k JOIN host_teams t ON t.id=k.team_id WHERE k.key_hash=?",
            params![sha256_hex(key)],
        )?;
        match row {
            Some(row) => Ok((self.unsealed(parse(&row)?)?, DivisionActor::Agent)),
            None => Ok((self.authenticate_team(key)?, DivisionActor::Human)),
        }
    }
    pub fn put_team(&self, team: &Team) -> Result<()> {
        let Some(agent_key) = &team.agent_key else {
            return self.put_team_row(team);
        };
        self.transaction(|| {
            self.put_team_row(team)?;
            self.run(
                "INSERT INTO host_agent_keys(team_id,key_hash) VALUES (?,?) ON CONFLICT(team_id) DO UPDATE SET key_hash=excluded.key_hash",
                params![&team.team_id, sha256_hex(agent_key)],
            )
        })
    }
    fn put_team_row(&self, team: &Team) -> Result<()> {
        let body = match &self.keys {
            Some(sealer) => {
                let mut team = team.clone();
                for key in keys_of(&mut team) {
                    *key = sealer.seal_alike(key.as_bytes())?;
                }
                encode(&team)?
            }
            None => encode(team)?,
        };
        self.run(
            "INSERT INTO host_teams(id,event_id,login_hash,body) VALUES (?,?,?,?) ON CONFLICT(id) DO UPDATE SET login_hash=excluded.login_hash,body=excluded.body",
            params![&team.team_id, &team.event_id, sha256_hex(&team.login_key), body],
        )
    }
    fn unsealed(&self, mut team: Team) -> Result<Team> {
        if let Some(sealer) = &self.keys {
            for key in keys_of(&mut team) {
                let opened = sealer.open(key).map(String::from_utf8);
                let Some(Ok(opened)) = opened else {
                    fail!("The keys of a team were sealed with another key.");
                };
                *key = opened;
            }
        }
        Ok(team)
    }

    /// `(sentAt, text)` of an AI-division team's single instruction.
    pub fn division_instruction(&self, team_id: &str) -> Result<Option<(String, String)>> {
        self.first(
            "SELECT sent_at,body FROM host_division_instructions WHERE team_id=?",
            params![team_id],
        )?
        .map(|row| Ok((text(&row, 0)?.to_owned(), text(&row, 1)?.to_owned())))
        .transpose()
    }
    /// False when this team already used its one instruction; the stored text never changes.
    pub fn put_division_instruction(&self, team_id: &str, sent: &str, body: &str) -> Result<bool> {
        let row = self.first(
            "INSERT INTO host_division_instructions(team_id,sent_at,body) VALUES (?,?,?) ON CONFLICT(team_id) DO NOTHING RETURNING team_id",
            params![team_id, sent, body],
        )?;
        Ok(row.is_some())
    }

    pub fn accounts(&self) -> Result<Vec<CompetitorAccount>> {
        self.bodies("SELECT body FROM host_accounts ORDER BY rowid DESC", &[])
    }
    pub fn account(
        &self,
        account_id: &str,
        binding: Option<&SimulatorAuthority>,
    ) -> Result<CompetitorAccount> {
        self.first(
            "SELECT body FROM host_accounts WHERE account_id=?",
            params![competitor_account_key(account_id, binding)?],
        )?
        .map(|row| parse(&row))
        .ok_or_else(|| refuse(404, "Competitor account not found."))?
    }
    pub fn put_account(&self, account: &CompetitorAccount) -> Result<()> {
        let key = competitor_account_key(
            &account.aws_account_id,
            account.simulator_authority.as_ref(),
        )?;
        self.run(
            "INSERT INTO host_accounts(account_id,body) VALUES (?,?) ON CONFLICT(account_id) DO UPDATE SET body=excluded.body",
            params![key, encode(account)?],
        )
    }
    pub fn delete_account(
        &self,
        account_id: &str,
        binding: Option<&SimulatorAuthority>,
    ) -> Result<()> {
        self.run(
            "DELETE FROM host_accounts WHERE account_id=?",
            params![competitor_account_key(account_id, binding)?],
        )
    }
    /// An event assignment remains authoritative until archival and physical cleanup.
    pub fn account_referenced(
        &self,
        account_id: &str,
        binding: Option<&SimulatorAuthority>,
    ) -> Result<bool> {
        for event in self.events()? {
            for team in self.teams(&event.event_id)? {
                let assigned = team.aws.as_ref().is_some_and(|aws| {
                    aws.account_id == account_id && aws.simulator_authority.as_ref() == binding
                });
                if !assigned {
                    continue;
                }
                if event.status != EventStatus::Archived {
                    return Ok(true);
                }
                let jobs = self.jobs_of(&event.event_id, &team.team_id)?;
                if jobs
                    .iter()
                    .any(|job| job.unit.is_some() || job.status != JobStatus::Deleted)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The environments with an accepted change that has not ended.
    pub fn unfinished_jobs(&self) -> Result<Vec<String>> {
        let rows = self.database.query(
            "SELECT id FROM host_jobs WHERE json_extract(body,'$.status') IN ('PENDING','IN_PROGRESS','DELETING') OR json_extract(body,'$.operation') IS NOT NULL ORDER BY rowid",
            &[],
        )?;
        rows.iter()
            .map(|row| text(row, 0).map(str::to_owned))
            .collect()
    }
    pub fn all_jobs(&self) -> Result<Vec<Job>> {
        self.pinning("SELECT body FROM host_jobs ORDER BY rowid", &[])
    }
    /// What a network adapter learned about environments, all or nothing.
    pub fn retain_networks(&self, updates: &[NetworkRetention]) -> Result<()> {
        self.transaction(|| {
            for update in updates {
                let mut job = self.job(&update.job_id)?;
                job.unit = Some(update.unit.clone());
                if let Some(status) = update.status {
                    job.status = status;
                }
                if update.error.is_some() {
                    job.error.clone_from(&update.error);
                }
                self.put_job(&job)?;
            }
            Ok(())
        })
    }
    pub fn event_jobs(&self, event_id: &str) -> Result<Vec<Job>> {
        self.pinning(
            "SELECT body FROM host_jobs WHERE event_id=? ORDER BY rowid",
            params![event_id],
        )
    }
    pub fn jobs_of(&self, event_id: &str, team_id: &str) -> Result<Vec<Job>> {
        self.pinning(
            "SELECT body FROM host_jobs WHERE event_id=? AND team_id=? ORDER BY rowid",
            params![event_id, team_id],
        )
    }
    /// Id only: a Battle job body carries the whole plugin bundle, too large to parse per poll.
    pub fn job_id(
        &self,
        event_id: &str,
        team_id: &str,
        problem_id: &str,
    ) -> Result<Option<String>> {
        self.first(
            "SELECT id FROM host_jobs WHERE event_id=? AND team_id=? AND problem_id=?",
            params![event_id, team_id, problem_id],
        )?
        .map(|row| text(&row, 0).map(str::to_owned))
        .transpose()
    }
    pub fn job(&self, id: &str) -> Result<Job> {
        self.pinning("SELECT body FROM host_jobs WHERE id=?", params![id])?
            .pop()
            .ok_or_else(|| refuse(404, "Deployment not found."))
    }
    pub fn put_job(&self, job: &Job) -> Result<()> {
        self.run(
            "INSERT INTO host_jobs(id,event_id,team_id,problem_id,body) VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![
                &job.job_id,
                &job.event_id,
                &job.team_id,
                &job.problem_id,
                self.encode_pinning(job)?
            ],
        )
    }

    pub fn uptime_state(&self, event: &str, team: &str, problem: &str) -> Result<UptimeState> {
        self.first(
            "SELECT body FROM host_uptime_state WHERE event_id=? AND team_id=? AND problem_id=?",
            params![event, team, problem],
        )?
        .map_or_else(|| Ok(UptimeState::default()), |row| parse(&row))
    }
    pub fn put_uptime_state(
        &self,
        event: &str,
        team: &str,
        problem: &str,
        state: &UptimeState,
    ) -> Result<()> {
        self.run(
            "INSERT INTO host_uptime_state(event_id,team_id,problem_id,body) VALUES (?,?,?,?) ON CONFLICT(event_id,team_id,problem_id) DO UPDATE SET body=excluded.body",
            params![event, team, problem, encode(state)?],
        )
    }
    pub fn uptime_overrides(
        &self,
        event: &str,
        team: &str,
        problem: &str,
    ) -> Result<Vec<UptimeOverride>> {
        self.database
            .query(
                "SELECT slot,override_url,updated_at FROM host_uptime_endpoints WHERE event_id=? AND team_id=? AND problem_id=? ORDER BY slot",
                params![event, team, problem],
            )?
            .iter()
            .map(|row| {
                Ok(UptimeOverride {
                    slot: text(row, 0)?.to_owned(),
                    override_url: text(row, 1)?.to_owned(),
                    updated_at: text(row, 2)?.to_owned(),
                })
            })
            .collect()
    }
    pub fn put_uptime_override(
        &self,
        event: &str,
        team: &str,
        problem: &str,
        entry: &UptimeOverride,
    ) -> Result<()> {
        self.run(
            "INSERT INTO host_uptime_endpoints(event_id,team_id,problem_id,slot,override_url,updated_at) VALUES (?,?,?,?,?,?) ON CONFLICT(event_id,team_id,problem_id,slot) DO UPDATE SET override_url=excluded.override_url,updated_at=excluded.updated_at",
            params![event, team, problem, &entry.slot, &entry.override_url, &entry.updated_at],
        )
    }
    pub fn delete_uptime_override(
        &self,
        event: &str,
        team: &str,
        problem: &str,
        slot: &str,
    ) -> Result<()> {
        self.run(
            "DELETE FROM host_uptime_endpoints WHERE event_id=? AND team_id=? AND problem_id=? AND slot=?",
            params![event, team, problem, slot],
        )
    }
    pub fn uptime_observed(
        &self,
        event: &str,
        team: &str,
        problem: &str,
        minute: i64,
    ) -> Result<bool> {
        let row = self.first(
            "SELECT 1 FROM host_uptime_observations WHERE event_id=? AND team_id=? AND problem_id=? AND minute=?",
            params![event, team, problem, minute],
        )?;
        Ok(row.is_some())
    }
    pub fn put_uptime_observation(&self, observation: &UptimeObservation) -> Result<()> {
        self.run(
            "INSERT INTO host_uptime_observations(event_id,team_id,problem_id,minute,body) VALUES (?,?,?,?,?)",
            params![
                &observation.event_id,
                &observation.team_id,
                &observation.problem_id,
                observation.minute,
                encode(observation)?
            ],
        )
    }
    /// Oldest first, both minutes included.
    pub fn uptime_observations(
        &self,
        event: &str,
        team: &str,
        problem: &str,
        first_minute: i64,
        last_minute: i64,
    ) -> Result<Vec<UptimeObservation>> {
        self.bodies(
            "SELECT body FROM host_uptime_observations WHERE event_id=? AND team_id=? AND problem_id=? AND minute BETWEEN ? AND ? ORDER BY minute",
            params![event, team, problem, first_minute, last_minute],
        )
    }

    pub(crate) fn setting(&self, key: &str) -> Result<Option<String>> {
        self.first("SELECT value FROM host_settings WHERE key=?", params![key])?
            .map(|row| text(&row, 0).map(str::to_owned))
            .transpose()
    }
    pub(crate) fn put_setting(&self, key: &str, value: &str) -> Result<()> {
        self.run(
            "INSERT INTO host_settings(key,value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )
    }

    /// The sealed credentials of one connection to a cloud other than AWS.
    pub(crate) fn team_connection(&self, provider: &str, slug: &str) -> Result<Option<String>> {
        self.setting(&connection_key(provider, slug))
    }
    pub(crate) fn put_team_connection(
        &self,
        provider: &str,
        slug: &str,
        sealed: &str,
    ) -> Result<()> {
        self.put_setting(&connection_key(provider, slug), sealed)
    }
    pub(crate) fn delete_team_connection(&self, provider: &str, slug: &str) -> Result<()> {
        self.run(
            "DELETE FROM host_settings WHERE key=?",
            params![connection_key(provider, slug)],
        )
    }
    /// How many connections to a cloud are registered.
    pub(crate) fn team_connections(&self, provider: &str) -> Result<i64> {
        let prefix = connection_key(provider, "");
        let length = prefix.len() as i64;
        let row = self.first(
            "SELECT count(*) FROM host_settings WHERE substr(key,1,?)=?",
            params![length, prefix],
        )?;
        integer(&row.unwrap_or_default(), 0)
    }

    fn organizer_key(&self) -> Result<Option<OrganizerKey>> {
        let Some(raw) = self.setting("local_organizer_key")? else {
            return Ok(None);
        };
        let invalid = || Fault::internal("Invalid local organizer key state.");
        let value: Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
        let hash = value
            .get("hash")
            .and_then(Value::as_str)
            .filter(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
            .ok_or_else(invalid)?;
        let version = value
            .get("version")
            .and_then(crate::js::safe_integer)
            .filter(|version| *version >= 1)
            .ok_or_else(invalid)?;
        Ok(Some(OrganizerKey {
            hash: hash.to_owned(),
            version,
        }))
    }
    pub fn organizer_key_enabled(&self) -> Result<bool> {
        Ok(self.organizer_key()?.is_some())
    }
    /// Enables key-only local authentication once, returning the new key only then. Organizer
    /// accounts and sessions from older revisions stay stored but can no longer sign in.
    pub fn ensure_organizer_key(&self, fresh: [u8; 32]) -> Result<Option<String>> {
        self.transaction(|| {
            if self.organizer_key_enabled()? {
                return Ok(None);
            }
            self.rotate_organizer_key(fresh).map(Some)
        })
    }
    /// The console key and its sessions stop working, and nothing brings them back by itself.
    pub(crate) fn remove_organizer_key(&self) -> Result<()> {
        self.run(
            "DELETE FROM host_settings WHERE key='local_organizer_key'",
            &[],
        )?;
        self.run("DELETE FROM host_sessions", &[])
    }
    /// The returned secret exists only in memory. Rotation never touches participant credentials.
    pub fn rotate_organizer_key(&self, fresh: [u8; 32]) -> Result<String> {
        let key = URL_SAFE_NO_PAD.encode(fresh);
        self.set_organizer_key(&key)?;
        Ok(key)
    }
    pub(crate) fn set_organizer_key(&self, key: &str) -> Result<()> {
        self.transaction(|| {
            let version = self.organizer_key()?.map_or(0, |key| key.version) + 1;
            if version > crate::js::MAX_SAFE_INTEGER {
                fail!("Organizer key version exhausted.");
            }
            self.put_setting(
                "local_organizer_key",
                &json!({ "hash": sha256_hex(key), "version": version }).to_string(),
            )?;
            self.run("DELETE FROM host_sessions", &[])
        })
    }
    /// The native host keeps its one pending opening in memory. A service shares the
    /// digest in its organization's rows so another process can redeem it exactly once.
    pub fn startup_code(&self, fresh: [u8; 32], now: i64) -> Result<String> {
        self.opening(URL_SAFE_NO_PAD.encode(fresh), now, false)
    }

    pub(crate) fn opening(&self, code: String, now: i64, shared: bool) -> Result<String> {
        let Some(key) = self.organizer_key()? else {
            bail!(401, "Invalid organizer key.")
        };
        let opening = crate::rules::local::Opening {
            digest: sha256_hex(&code),
            until: now + 600_000,
            version: key.version,
        };
        if shared {
            self.put_setting("organizer_opening", &serde_json::to_string(&opening)?)?;
        } else {
            self.startup.replace(Some(opening));
        }
        Ok(code)
    }

    /// The caller consumes the code and issues a session in the same transaction.
    pub(crate) fn consume_startup_code(&self, code: &str, now: i64, shared: bool) -> Result<i64> {
        let pending: Option<crate::rules::local::Opening> = if shared {
            self.setting("organizer_opening")?
                .map(|value| serde_json::from_str(&value))
                .transpose()?
        } else {
            None
        };
        let mut local = self.startup.borrow_mut();
        let opening = if shared {
            pending.as_ref()
        } else {
            local.as_ref()
        };
        let Some(version) = opening.and_then(|pending| pending.redeem(&sha256_hex(code), now))
        else {
            bail!(401, "Invalid organizer key.")
        };
        if shared {
            self.run(
                "DELETE FROM host_settings WHERE key='organizer_opening'",
                &[],
            )?;
        } else {
            local.take();
        }
        Ok(version)
    }

    pub fn verify_organizer_key(&self, key: &str) -> Result<i64> {
        match self.organizer_key()? {
            Some(current) if same_digest(&sha256_hex(key), &current.hash) => Ok(current.version),
            _ => Err(refuse(401, "Invalid organizer key.")),
        }
    }

    pub fn prerequisite_gate(&self) -> Result<bool> {
        Ok(self.setting("flag:challengePrerequisiteGate")?.as_deref() == Some("true"))
    }
    pub fn set_prerequisite_gate(&self, enabled: bool) -> Result<()> {
        self.put_setting(
            "flag:challengePrerequisiteGate",
            if enabled { "true" } else { "false" },
        )
    }

    /// Only organizer-key sessions are issued; a rotated key version cannot mint a new one.
    pub fn add_session(
        &self,
        token: &str,
        refresh: &str,
        expires: i64,
        now: i64,
        key_version: i64,
    ) -> Result<()> {
        if self.organizer_key()?.map(|key| key.version) != Some(key_version) {
            bail!(401, "Host authentication changed. Sign in again.");
        }
        self.run("DELETE FROM host_sessions WHERE expires<=?", params![now])?;
        self.run(
            "INSERT INTO host_sessions(token_hash,refresh_hash,user_id,identity_id,auth_method,auth_version,issued_at,last_seen,expires) VALUES (?,?,NULL,NULL,'host-key',?,?,?,?)",
            params![sha256_hex(token), sha256_hex(refresh), key_version, now, now, expires],
        )
    }
    /// Legacy `local-password` and `saml` rows can remain in an older database. They are rejected
    /// here, like any session whose organizer-key version is no longer current. A session keeps
    /// its issued eight-hour deadline without an idle limit.
    pub fn authenticate_admin(&self, token: &str, now: i64) -> Result<OrganizerPrincipal> {
        if is_member_session(token) {
            let (member, role) = self.organizing_member(token, now)?;
            return Ok(OrganizerPrincipal {
                role,
                member: Some(member),
            });
        }
        let hash = sha256_hex(token);
        let row = self.first(
            "SELECT user_id,identity_id,auth_method,auth_version,expires,last_seen FROM host_sessions WHERE token_hash=?",
            params![&hash],
        )?;
        let expired = || refuse(401, "Host session expired or invalid.");
        let row = row.ok_or_else(expired)?;
        let valid = integer(&row, 4)? > now
            && text(&row, 2)? == "host-key"
            && row[0] == SqlValue::Null
            && row[1] == SqlValue::Null
            && self.organizer_key()?.map(|key| key.version) == Some(integer(&row, 3)?);
        if !valid {
            return Err(expired());
        }
        // A record for people, not a limit: reading must not write every time.
        if now - integer(&row, 5)? >= SEEN_EVERY_MS {
            self.run(
                "UPDATE host_sessions SET last_seen=? WHERE token_hash=?",
                params![now, &hash],
            )?;
        }
        Ok(OrganizerPrincipal {
            role: OrganizerRole::Admin,
            member: None,
        })
    }
    /// A revocation handle only revokes its own session.
    pub fn revoke_session(&self, refresh: &str) -> Result<()> {
        self.run(
            "DELETE FROM host_sessions WHERE refresh_hash=?",
            params![sha256_hex(refresh)],
        )
    }

    pub fn receipt(&self, team: &str, nonce: &str, fingerprint: &str) -> Result<Option<Receipt>> {
        let row = self.first(
            "SELECT fingerprint,status,body FROM host_requests WHERE team_id=? AND nonce=?",
            params![team, nonce],
        )?;
        let Some(row) = row else { return Ok(None) };
        if text(&row, 0)? != fingerprint {
            bail!(409, "Idempotency key was used for a different request.");
        }
        let status = u16::try_from(integer(&row, 1)?)
            .map_err(|_| Fault::internal("Invalid stored receipt status."))?;
        Ok(Some(Receipt {
            status,
            body: decode(text(&row, 2)?)?,
        }))
    }
    pub fn put_receipt(
        &self,
        team: &str,
        nonce: &str,
        fingerprint: &str,
        status: u16,
        body: &Map<String, Value>,
    ) -> Result<()> {
        self.run(
            "INSERT INTO host_requests(team_id,nonce,fingerprint,status,body) VALUES (?,?,?,?,?)",
            params![team, nonce, fingerprint, i64::from(status), encode(body)?],
        )
    }

    pub fn notifications(&self, event_id: &str) -> Result<Vec<Value>> {
        self.bodies(
            "SELECT body FROM host_notifications WHERE event_id=? ORDER BY rowid DESC LIMIT 100",
            params![event_id],
        )
    }
    pub fn notify(&self, event_id: &str, notification_id: &str, body: &Value) -> Result<()> {
        self.run(
            "INSERT INTO host_notifications(id,event_id,body) VALUES (?,?,?)",
            params![notification_id, event_id, encode(body)?],
        )
    }

    pub fn close(&self) -> Result<()> {
        if self.closed.get() {
            return Ok(());
        }
        self.database.close()?;
        self.closed.set(true);
        Ok(())
    }
}
