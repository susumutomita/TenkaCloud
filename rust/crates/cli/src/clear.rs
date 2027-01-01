//! `tenkacloud clear`: removes local history, containers and Simulator state, and keeps the
//! organizer's access, settings and account connections.

use std::io::{BufRead, IsTerminal};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use rustix::fs::{AtFlags, unlinkat};
use serde_json::json;
use tenkacloud_cloud::{Backend, CloudFormationEngine};
use tenkacloud_core::db::{SqlDatabase, integer, text};
use tenkacloud_core::engine::{InternetAccessGrant, NetworkRetention, NetworkState, RuntimeEngine};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{DefinitionKind, HostedEvent, Job, JobStatus, Team};
use tenkacloud_core::store::HostStore;
use tenkacloud_core::{fail, params};
use tenkacloud_docker::{
    DockerCli, DockerHosting, DockerHostingEngine, RuntimeDirectory, runtime_directories,
};
use tenkacloud_files::{
    has_database_state, io_fault, is_private_directory, is_private_file, lstat, open_read,
    prepare_database, same_file,
};
use tenkacloud_network::NetworkGuard;
use tenkacloud_sqlite::LocalDatabase;

use crate::bundled::STATE;
use crate::options::{Arguments, data_directory};
use crate::platform::LocalPlatform;
use crate::server::{local_job_description, local_runtime_failure};

/// Rows that refer to others first.
const HISTORY: [&str; 20] = [
    "host_disruption_executions",
    "host_disruption_requests",
    "host_audit_pending_jobs",
    "host_audit_records",
    "host_audit_status",
    "host_registration_claims",
    "host_agent_keys",
    "host_division_instructions",
    "host_registrations",
    "host_problem_completions",
    "host_uptime_observations",
    "host_uptime_endpoints",
    "host_uptime_state",
    "host_notifications",
    "host_requests",
    "host_coordination",
    "host_jobs",
    "host_teams",
    "host_internet_grants",
    "host_events",
];
const RETAINED: [&str; 12] = [
    "host_schema",
    "host_settings",
    "host_sessions",
    "host_accounts",
    "host_organizer_users",
    "host_organizer_identities",
    "host_saml_config",
    "host_saml_pending",
    "host_saml_request_cache",
    "host_saml_assertions",
    "host_saml_receipts",
    "sqlite_sequence",
];

const QUESTION: &str = "Clear this local history and the listed Docker and Simulator data? [y/N] ";

#[derive(Debug)]
pub struct ClearOptions {
    pub directory: PathBuf,
    /// Only show what would be removed.
    pub plan: bool,
    /// The plan was reviewed; do not ask.
    pub yes: bool,
    pub help: bool,
}

impl ClearOptions {
    pub fn parse(arguments: &[String], home: &Path) -> Result<Self> {
        let long = |argument: &String| match argument.as_str() {
            "-y" => "--yes".to_owned(),
            _ => argument.clone(),
        };
        let arguments: Vec<String> = arguments.iter().map(long).collect();
        let parsed = Arguments::parse(&arguments, &["data"], &["plan", "yes", "help"])?;
        Ok(Self {
            directory: data_directory(&parsed, home)?,
            plan: parsed.flag("plan"),
            yes: parsed.flag("yes"),
            help: parsed.flag("help"),
        })
    }
}

/// Asks in this terminal; anything but yes keeps everything.
pub fn confirm(question: &str) -> Result<bool> {
    let automated = std::env::var_os("CI").is_some_and(|value| !value.is_empty());
    let mut input = std::io::stdin().lock();
    if automated || !input.is_terminal() {
        fail!(
            "This asks first, in an interactive terminal. Anywhere else, say --yes once you know what it does."
        );
    }
    crate::output::ask(question);
    let mut answer = String::new();
    // A closed terminal answers nothing.
    let _ = input.read_line(&mut answer);
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn tables(database: &dyn SqlDatabase) -> Result<Vec<String>> {
    // The host's schemas use foreign keys, never triggers. A trigger on a history table could
    // delete settings even when every table is known.
    let triggers = "SELECT 1 FROM sqlite_master WHERE type='trigger' LIMIT 1";
    if !database.query(triggers, &[])?.is_empty() {
        fail!("Unexpected database trigger; refusing to clear history or retained settings.");
    }
    let present = database.query("SELECT name FROM sqlite_master WHERE type='table'", &[])?;
    let present = present.iter().map(|row| Ok(text(row, 0)?.to_owned()));
    let present = present.collect::<Result<Vec<String>>>()?;
    let known = |name: &String| HISTORY.contains(&&**name) || RETAINED.contains(&&**name);
    if !present.iter().all(known) {
        fail!(
            "Unknown database tables; refusing to clear history without a reviewed cleanup plan."
        );
    }
    Ok(present)
}

/// Only the live database and its SQLite sidecars. Never follow a link, open the
/// database for recovery or glob for files that could include backups.
#[derive(PartialEq, Eq)]
struct PracticeFile {
    name: String,
    device: u64,
    inode: u64,
    size: u64,
    modified: SystemTime,
}

fn practice_files(data: &Path, owner: Backend) -> Result<Vec<PracticeFile>> {
    let directory = data.join(owner.directory());
    let Some(stat) = lstat(&directory)? else {
        return Ok(Vec::new());
    };
    if !is_private_directory(&stat) {
        fail!("Unsafe Simulator data directory. History retained.");
    }
    let mut files = Vec::new();
    for suffix in ["-journal", "-wal", "-shm", ""] {
        let name = format!("{STATE}{suffix}");
        let path = directory.join(&name);
        let Some(stat) = lstat(&path)? else { continue };
        if !is_private_file(&stat) {
            fail!("Unsafe Simulator file {STATE}{suffix}. History retained.");
        }
        files.push(PracticeFile {
            modified: stat.modified().map_err(|error| io_fault(&path, &error))?,
            name,
            device: stat.dev(),
            inode: stat.ino(),
            size: stat.len(),
        });
    }
    Ok(files)
}

/// Docker cleanup may take time. Check all targets again, then unlink only by
/// name in the checked directory, even if the path is replaced with a link.
fn remove_practice(data: &Path, owner: Backend, reviewed: &[PracticeFile]) -> Result<()> {
    let path = data.join(owner.directory());
    let fault = |error| io_fault(&path, &error);
    let directory = (!reviewed.is_empty())
        .then(|| open_read(&path))
        .transpose()
        .map_err(fault)?;
    if practice_files(data, owner)? != reviewed {
        fail!("Simulator data changed during cleanup. History retained.");
    }
    let Some(directory) = directory else {
        return Ok(());
    };
    let Some(stat) = lstat(&path)? else {
        fail!("Simulator directory disappeared.")
    };
    if !is_private_directory(&stat) || !same_file(&stat, &directory).map_err(fault)? {
        fail!("Simulator directory changed during cleanup. History retained.");
    }
    for file in reviewed {
        unlinkat(&directory, &file.name, AtFlags::empty())
            .map_err(|error| io_fault(&path.join(&file.name), &error.into()))?;
    }
    Ok(())
}

/// Check every retained unit, including failed jobs and archived events. Only the
/// identifiers of a known Simulator stack belong in the plan, never its outputs.
fn check_ownership(
    database: &dyn SqlDatabase,
    events: &[HostedEvent],
    job: &Job,
) -> Result<Option<String>> {
    let kind = job.kind()?;
    if job.unit.is_none() {
        return Ok(None);
    }
    let place = match kind {
        DefinitionKind::Application => fail!(
            "The application of job {} may still run; start the host with its --application option and tear the environment down before clearing local history.",
            json!(job.job_id)
        ),
        DefinitionKind::Cloudformation => {
            let rows = database.query(
                "SELECT body FROM host_teams WHERE id=?",
                params![&job.team_id],
            )?;
            if let Some(row) = rows.first()
                && let Ok(team) = serde_json::from_str::<Team>(text(row, 0)?)
                && let Some(unit) = CloudFormationEngine::simulator_stack(job, &team)
            {
                let scope = if unit.simulator_authority.is_some() {
                    "External Simulator record (environment retained)"
                } else {
                    "Simulator environment"
                };
                return Ok(Some(format!(
                    "{scope}: event={} team={} problem={} job={} stack={}",
                    json!(job.event_id),
                    json!(job.team_id),
                    json!(job.problem_id),
                    json!(job.job_id),
                    json!(unit.stack_name)
                )));
            }
            "AWS"
        }
        DefinitionKind::Cloud => "Cloud",
        DefinitionKind::Compose | DefinitionKind::Coordination | DefinitionKind::Submission => {
            return Ok(None);
        }
    };
    let event = events.iter().find(|event| event.event_id == job.event_id);
    let name = event
        .map(|event| format!(" ({})", json!(event.name)))
        .unwrap_or_default();
    fail!(
        "{place} ownership remains for job {} in event {}{name}. This environment could not be verified as simulated. Use the reviewed cloud cleanup workflow before clearing local history.",
        json!(job.job_id),
        json!(job.event_id)
    )
}

struct Plan {
    events: Vec<HostedEvent>,
    jobs: Vec<Job>,
    simulated: Vec<String>,
    practice: [Vec<PracticeFile>; 2],
    teams: i64,
    /// Of every row that would be deleted.
    fingerprint: String,
}

impl Plan {
    fn read(database: &dyn SqlDatabase, data: &Path) -> Result<Self> {
        let present = tables(database)?;
        let mut content = String::new();
        for table in HISTORY {
            if present.iter().any(|name| name == table) {
                let rows = database.query(&format!("SELECT * FROM {table} ORDER BY rowid"), &[])?;
                content.push_str(&sha256_hex(format!("{rows:?}")));
            } else {
                content.push_str(&sha256_hex("[]"));
            }
        }
        let bodies = |table: &str| {
            let rows = database.query(&format!("SELECT body FROM {table} ORDER BY id"), &[])?;
            let bodies = rows.iter().map(|row| Ok(text(row, 0)?.to_owned()));
            bodies.collect::<Result<Vec<String>>>()
        };
        let parse = |body: String| Ok(serde_json::from_str(&body)?);
        let events = bodies("host_events")?.into_iter().map(parse);
        let events = events.collect::<Result<Vec<HostedEvent>>>()?;
        let mut jobs = Vec::new();
        let mut simulated = Vec::new();
        for body in bodies("host_jobs")? {
            let job: Job = serde_json::from_str(&body)?;
            if let Some(environment) = check_ownership(database, &events, &job)? {
                simulated.push(environment);
            }
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
            if job.job_id.is_empty() || !job.job_id.bytes().all(plain) {
                fail!("Unsafe runtime job ID; history retained.");
            }
            jobs.push(job);
        }
        let teams = database.query("SELECT count(*) FROM host_teams", &[])?;
        Ok(Self {
            events,
            jobs,
            simulated,
            practice: [
                practice_files(data, Backend::Go)?,
                practice_files(data, Backend::Rust)?,
            ],
            teams: teams.first().map_or(Ok(0), |row| integer(row, 0))?,
            fingerprint: sha256_hex(content),
        })
    }

    /// Environments whose containers this host still has to remove.
    fn owned(&self) -> Result<Vec<&Job>> {
        let mut owned = Vec::new();
        for job in self.jobs.iter().filter(|job| job.unit.is_some()) {
            if job.kind()? == DefinitionKind::Compose {
                owned.push(job);
            }
        }
        Ok(owned)
    }

    fn announce(
        &self,
        data: &Path,
        directories: &[RuntimeDirectory],
        write: &mut dyn FnMut(String),
    ) -> Result<()> {
        let quoted = |path: PathBuf| json!(path.to_string_lossy()).to_string();
        write(format!(
            "Local history database: {} (database file and organizer access retained)",
            quoted(data.join("hosting.sqlite"))
        ));
        write(format!(
            "Delete {} events, {} teams, {} jobs, participant keys, scores, snapshots, submissions, registration, audit, uptime and disruption history.",
            self.events.len(),
            self.teams,
            self.jobs.len()
        ));
        for event in &self.events {
            write(format!(
                "Event {}: {}",
                json!(event.event_id),
                json!(event.name)
            ));
        }
        for environment in &self.simulated {
            write(environment.clone());
        }
        if self.practice.iter().any(|files| !files.is_empty()) {
            write(
                "Delete all environments in the bundled Simulator, including unfinished work."
                    .to_owned(),
            );
            for (owner, files) in [Backend::Go, Backend::Rust].into_iter().zip(&self.practice) {
                let directory = data.join(owner.directory());
                for file in files {
                    write(format!(
                        "  Remove file: {}",
                        quoted(directory.join(&file.name))
                    ));
                }
            }
        } else if !self.simulated.is_empty() {
            write("No bundled Simulator database was found. Only local records will be cleared for these environments.".to_owned());
        }
        if !self.simulated.is_empty() || self.practice.iter().any(|files| !files.is_empty()) {
            write("External Simulator environments (--simulator-endpoint or --simulator-connections) remain on their servers. Only their local history is cleared.".to_owned());
        }
        for job in self.owned()? {
            write(format!(
                "Remove owned Docker environment: {}",
                local_job_description(job)
            ));
        }
        for directory in directories {
            let origin = if directory.legacy { "legacy" } else { "owned" };
            write(format!(
                "Remove {origin} generated runtime directory: {}",
                quoted(directory.path.clone())
            ));
            for file in &directory.files {
                write(format!(
                    "  Remove file: {}",
                    quoted(directory.path.join(file))
                ));
            }
        }
        write(format!(
            "Compose down --volumes removes the listed projects' containers, writable layers, volumes and networks, including unfinished work. Generated Compose plans and problem seeds in {} are removed only when owned. Organizer keys, settings, account connections, installed problems and cached plugin code are retained. This cannot be undone without a backup.",
            quoted(data.join("runtimes"))
        ));
        Ok(())
    }
}

/// Removes the containers of this data directory's environments, and only those.
pub fn docker_environments(data: &Path, store: &Rc<HostStore>) -> Result<Rc<dyn RuntimeEngine>> {
    let hosting = DockerHosting {
        problems: Vec::new(),
        data: data.to_owned(),
        network_pool: None,
        competition_network: false,
        uncontained: None,
    };
    let guard = Rc::new(NetworkGuard::native()?);
    let platform = Rc::new(LocalPlatform);
    let engine = DockerHostingEngine::new(hosting, DockerCli::native(), guard, platform);
    engine.bind_network_state(Rc::new(Ledger(Rc::clone(store))))?;
    Ok(Rc::new(engine))
}

/// `data` is the stopped host's directory; the caller keeps others from starting one meanwhile.
/// `engine` is asked for only when containers have to be removed.
pub async fn clear_history(
    data: &Path,
    options: &ClearOptions,
    write: &mut dyn FnMut(String),
    confirm: impl FnOnce(&str) -> Result<bool>,
    engine: impl FnOnce(&Path, &Rc<HostStore>) -> Result<Rc<dyn RuntimeEngine>>,
) -> Result<()> {
    let path = data.join("hosting.sqlite");
    if !has_database_state(&path)? {
        fail!("No existing local host database to clear.");
    }
    let preview = LocalDatabase::open_read_only(&path)?;
    let plan = Plan::read(&preview, data);
    preview.close()?;
    let plan = plan?;
    let directories = runtime_directories(data, &plan.jobs)?;
    plan.announce(data, &directories, write)?;
    if options.plan {
        return Ok(());
    }
    if !options.yes && !confirm(QUESTION)? {
        write("Cancelled. Local history, Docker data and Simulator data are unchanged.".to_owned());
        return Ok(());
    }
    prepare_database(&path)?;
    let database = Rc::new(LocalDatabase::open(&path)?);
    let store = Rc::new(HostStore::open(Rc::clone(&database) as _)?);
    let target = Target {
        data,
        database: &*database,
        store: &store,
    };
    let cleared = target.clear((&plan, &directories), write, engine).await;
    store.close()?;
    cleared?;
    write("Local event history and the listed Docker and Simulator data cleared. Organizer access and settings retained. Run tenkacloud start to create a new event.".to_owned());
    Ok(())
}

/// The opened state of the stopped host.
struct Target<'a> {
    data: &'a Path,
    database: &'a dyn SqlDatabase,
    store: &'a Rc<HostStore>,
}

impl Target<'_> {
    async fn clear(
        &self,
        (reviewed, directories): (&Plan, &[RuntimeDirectory]),
        write: &mut dyn FnMut(String),
        engine: impl FnOnce(&Path, &Rc<HostStore>) -> Result<Rc<dyn RuntimeEngine>>,
    ) -> Result<()> {
        let current = Plan::read(self.database, self.data)?;
        if current.fingerprint != reviewed.fingerprint {
            fail!(
                "Local state changed while confirming; inspect the new plan and retry. History retained."
            );
        }
        if current.practice != reviewed.practice {
            fail!(
                "Simulator data changed while confirming. Review the new plan and retry. History retained."
            );
        }
        if runtime_directories(self.data, &current.jobs)? != directories {
            fail!(
                "Runtime file targets changed while confirming; review the new plan and retry. History retained."
            );
        }
        let owned = current.owned()?;
        if !owned.is_empty() {
            let engine = engine(self.data, self.store)?;
            self.remove_environments(&owned, &*engine, write).await?;
        }
        for directory in directories {
            directory.remove(self.data, &self.store.job(&directory.job_id)?)?;
        }
        self.store.transaction(|| {
            // Check with the database write lock held too. A new cloud record must
            // never be swept up by the table-wide deletes after Docker has run.
            let present = tables(self.database)?;
            for job in self.store.all_jobs()? {
                check_ownership(self.database, &current.events, &job)?;
            }
            for table in HISTORY {
                if present.iter().any(|name| name == table) {
                    self.database.exec(&format!("DELETE FROM {table}"))?;
                }
            }
            // A failed file removal rolls back the history deletion.
            remove_practice(self.data, Backend::Go, &reviewed.practice[0])?;
            remove_practice(self.data, Backend::Rust, &reviewed.practice[1])
        })
    }

    async fn remove_environments(
        &self,
        owned: &[&Job],
        engine: &dyn RuntimeEngine,
        write: &mut dyn FnMut(String),
    ) -> Result<()> {
        let mut failed = 0;
        for job in owned {
            let removed = engine.stop(job).await.and_then(|()| {
                // Recorded one by one: a retry continues where a failure stopped this run.
                let mut job = (*job).clone();
                job.unit = None;
                job.status = JobStatus::Deleted;
                job.operation = None;
                job.error = None;
                job.resume_after_local_down = false;
                self.store.put_job(&job)
            });
            if let Err(error) = removed {
                failed += 1;
                write(format!(
                    "Cleanup failed: {}; {}. Ownership and history retained.",
                    local_job_description(job),
                    local_runtime_failure(Some(&error.to_string()))
                ));
            }
        }
        if failed > 0 {
            fail!(
                "{failed} owned Docker environments could not be removed; all event/history rows are retained. Retry tenkacloud clear after resolving the reported failures."
            );
        }
        Ok(())
    }
}

/// Lets the engine record what its network adapter learns while it removes environments.
struct Ledger(Rc<HostStore>);

impl NetworkState for Ledger {
    fn internet_grant(&self, _: &str, _: &str) -> Result<Option<InternetAccessGrant>> {
        // Removal opens no route.
        Ok(None)
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        self.0.all_jobs()
    }
    fn retain(&self, updates: &[NetworkRetention]) -> Result<()> {
        self.0.retain_networks(updates)
    }
}
