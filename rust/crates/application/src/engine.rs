//! Runs applications with their own start command and connects them to stacks, logs and checks.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::rc::Rc;

use async_trait::async_trait;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tenkacloud_cloud::{ReadStack, StackReader, stack_timeline};
use tenkacloud_core::engine::{Applications, DeploymentLogOptions, Retain};
use tenkacloud_core::error::{Result, refuse_as};
use tenkacloud_core::model::{Job, Problem};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{bail, fail, js};
use tenkacloud_docker::{Uncontained, Verdict};
use tenkacloud_files::io_fault;
use tokio::net::TcpListener;
use tokio::process::Command;

use crate::definition::{Application, SINGLE_CHECK, Settings, load_application_problem};
use crate::draft::{describe_application, problem_directory};
use crate::judge::{Context, TIME_LIMIT, judge};
use crate::process::{ApplicationProcess, Exited, Launch, STOP_STEPS, StopSteps};
use crate::stacks::{output_value, reader};
use crate::startup::{Started, Startup};

/// The label under which participants find the simulator's own way into the application.
const BROWSER_LABEL: &str = "Open the application (run in a terminal)";

/// How often and for how long the engine looks at an application, in milliseconds.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll_ms: u64,
    /// How long nothing may change before an application counts as only waiting.
    pub settle_ms: i64,
    pub watch_ms: u64,
    pub stop: StopSteps,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll_ms: 1_000,
            settle_ms: 20_000,
            watch_ms: 5_000,
            stop: STOP_STEPS,
        }
    }
}

pub struct Hosting {
    pub data_directory: PathBuf,
    /// Problem directories, or applications that become a draft problem.
    pub paths: Vec<PathBuf>,
    /// The command that starts the simulator for applications; without it they use the one that
    /// they find.
    pub simulator: Option<Vec<OsString>>,
    pub timing: Timing,
}

/// What an environment owns on this machine; durable before the application can create anything.
#[derive(Serialize, Deserialize)]
struct Unit {
    kind: Kind,
    /// Distinguishes this application's environments that run at the same time.
    slot: usize,
    environment: IndexMap<String, String>,
    /// Whether a container engine answered before the application started, which can have used it.
    #[serde(default)]
    containers: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Application,
}

impl Unit {
    fn of(job: &Job) -> Result<Self> {
        match &job.unit {
            Some(unit) => Ok(serde_json::from_str(unit)?),
            None => bail!(409, "This environment has no running application."),
        }
    }

    async fn remove_containers(&self) -> Result<bool> {
        match self.environment.get("COMPOSE_PROJECT_NAME") {
            Some(project) => remove_containers("docker", project, self.containers).await,
            None => Ok(false),
        }
    }
}

/// What a started application offers; kept beside its process so a restarted host has it too.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Ready {
    access: IndexMap<String, String>,
    regions: Vec<String>,
}

struct Slot {
    problem_id: String,
    number: usize,
}

struct Inner {
    data_directory: PathBuf,
    problems: Rc<Vec<Problem>>,
    simulator: Option<Vec<OsString>>,
    timing: Timing,
    platform: Rc<dyn Platform>,
    /// One per job, so that everything that ends an application waits for the same end.
    processes: RefCell<HashMap<String, Rc<ApplicationProcess>>>,
    running: RefCell<HashMap<String, Rc<Ready>>>,
    slots: RefCell<HashMap<String, Slot>>,
    progress: RefCell<HashMap<String, String>>,
}

#[derive(Clone)]
pub struct ApplicationEngine(Rc<Inner>);

async fn free_port() -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
    match listener.and_then(|listener| listener.local_addr()) {
        Ok(address) => Ok(address.port()),
        Err(error) => fail!("No free port was found: {error}"),
    }
}

/// Removes the containers, networks and volumes of one Compose project. The project name is this
/// host's own, so containers that the organizer started by hand are never touched. Says whether a
/// container engine answered: one that is `expected` to has to, or nobody knows what is left.
async fn remove_containers(docker: &str, project: &str, expected: bool) -> Result<bool> {
    let docker = async |arguments: &[&str]| {
        let mut command = Command::new(docker);
        command.args(arguments).stdin(Stdio::null()).output().await
    };
    let label = format!("label=com.docker.compose.project={project}");
    let reason = |refused: &Output| String::from_utf8_lossy(&refused.stderr).trim().to_owned();
    let listed = docker(&["ps", "--all", "--quiet", "--filter", &label]).await;
    let unknown = match listed {
        Ok(listed) if listed.status.success() => {
            if listed.stdout.trim_ascii().is_empty() {
                return Ok(true);
            }
            None
        }
        Ok(refused) => Some(reason(&refused)),
        Err(error) => Some(error.to_string()),
    };
    if let Some(unknown) = unknown {
        if expected {
            fail!(
                "Docker does not say whether containers of {project} are left. Start it and try again: {}",
                js::truncate(&unknown, 500)
            );
        }
        return Ok(false);
    }
    let down = [
        "compose",
        "-p",
        project,
        "down",
        "--volumes",
        "--remove-orphans",
    ];
    let reason = match docker(&down).await {
        Ok(removed) if removed.status.success() => return Ok(true),
        Ok(refused) => reason(&refused),
        Err(error) => error.to_string(),
    };
    fail!(
        "The containers of {project} were not removed: {}",
        js::truncate(&reason, 500)
    )
}

/// The simulator's own way into the application, once a page is published.
fn browser_command(sdk: &Path) -> Option<PathBuf> {
    let command = sdk.join("open-browser");
    let pages = fs::read_to_string(sdk.join("browser-pages")).ok()?;
    (command.exists() && !pages.trim().is_empty()).then_some(command)
}

impl ApplicationEngine {
    pub fn new(hosting: Hosting, platform: Rc<dyn Platform>) -> Result<Self> {
        let drafts = hosting.data_directory.join("applications");
        let problem = |path: &PathBuf| {
            let real = path
                .canonicalize()
                .map_err(|error| io_fault(path, &error))?;
            let draft = problem_directory(&real, &drafts)?;
            if draft.directory != real {
                let verb = if draft.created { "Created" } else { "Using" };
                platform.log(&format!(
                    "Application {}: {}. {verb} its problem in {}; edit the text, points and checks there.",
                    real.display(),
                    describe_application(&real)?,
                    draft.directory.display()
                ));
            }
            load_application_problem(&draft.directory)
        };
        let problems = hosting
            .paths
            .iter()
            .map(problem)
            .collect::<Result<Vec<_>>>()?;
        Ok(Self(Rc::new(Inner {
            data_directory: hosting.data_directory,
            problems: Rc::new(problems),
            simulator: hosting.simulator,
            timing: hosting.timing,
            platform,
            processes: RefCell::default(),
            running: RefCell::default(),
            slots: RefCell::default(),
            progress: RefCell::default(),
        })))
    }
}

impl Inner {
    fn process(&self, job: &Job) -> Result<Rc<ApplicationProcess>> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
        if job.job_id.is_empty() || !job.job_id.bytes().all(plain) {
            fail!("Unsafe runtime job ID.");
        }
        let mut processes = self.processes.borrow_mut();
        let process = processes.entry(job.job_id.clone()).or_insert_with(|| {
            let directory = self
                .data_directory
                .join("application-runs")
                .join(&job.job_id);
            let platform = Rc::clone(&self.platform);
            Rc::new(ApplicationProcess::new(
                directory,
                platform,
                self.timing.stop,
            ))
        });
        Ok(Rc::clone(process))
    }

    /// The lowest free one, so a later start finds the images that an earlier one built.
    fn claim(&self, job: &Job, instances: usize) -> Result<usize> {
        let mut slots = self.slots.borrow_mut();
        let others = slots
            .iter()
            .filter(|(id, slot)| **id != job.job_id && slot.problem_id == job.problem_id);
        let used: HashSet<usize> = others.map(|(_, slot)| slot.number).collect();
        if used.len() >= instances {
            bail!(
                409,
                "This application runs at most {instances} time(s) at once on this machine. Tear down another environment of it, or raise \"instances\" in its application.json."
            );
        }
        let number = (1..=instances).find(|number| !used.contains(number));
        let number = number.unwrap_or(1);
        self.keep_slot(&mut slots, job, number);
        Ok(number)
    }

    fn keep_slot(&self, slots: &mut HashMap<String, Slot>, job: &Job, number: usize) {
        let problem_id = job.problem_id.clone();
        slots.insert(job.job_id.clone(), Slot { problem_id, number });
    }

    async fn environment(
        &self,
        job: &Job,
        settings: &Settings,
        slot: usize,
    ) -> Result<IndexMap<String, String>> {
        let data = self.data_directory.display();
        let owner = js::sha256_hex(format!("{data}\n{}", job.problem_id));
        let name = format!("tenka-{}-{slot}", &owner[..8]);
        let mut values = IndexMap::from([("COMPOSE_PROJECT_NAME".to_owned(), name.clone())]);
        for (key, value) in &settings.environment {
            let mut value = value.replace("{name}", &name);
            if value.contains("{port}") {
                value = value.replace("{port}", &free_port().await?.to_string());
            }
            values.insert(key.clone(), value);
        }
        Ok(values)
    }

    async fn begin(
        self: &Rc<Self>,
        job: &Job,
        slot: usize,
        settings: Settings,
        owned: &RefCell<Option<Unit>>,
        retain: &mut dyn FnMut(Option<String>) -> Result<()>,
    ) -> Result<()> {
        let process = self.process(job)?;
        let mut unit = Unit {
            kind: Kind::Application,
            slot,
            environment: self.environment(job, &settings, slot).await?,
            containers: false,
        };
        unit.containers = unit.remove_containers().await?;
        retain(Some(serde_json::to_string(&unit)?))?;
        // A manifest that is written in the same second as this start belongs to it.
        let since = self.platform.now() - 1_000;
        let launched = process.launch(&Launch {
            command: &settings.command,
            directory: &settings.directory,
            environment: &unit.environment,
            simulator: self.simulator.as_deref(),
        });
        *owned.borrow_mut() = Some(unit);
        let exited = launched?;
        self.platform.log(&format!(
            "{}: {} in {}. Output: {}",
            job.problem_id,
            settings.command.join(" "),
            settings.directory.display(),
            process.log().display()
        ));
        self.wait_until_ready(job, process, exited, Rc::new(settings), since)
            .await
    }

    async fn wait_until_ready(
        self: &Rc<Self>,
        job: &Job,
        process: Rc<ApplicationProcess>,
        exited: Exited,
        settings: Rc<Settings>,
        since: i64,
    ) -> Result<()> {
        let end = Rc::new(RefCell::new(None));
        // Ready applications are watched further below; until then only the outcome matters.
        let adopted = Rc::new(Cell::new(None::<Rc<Ready>>));
        {
            let (end, adopted) = (Rc::clone(&end), Rc::clone(&adopted));
            let (inner, process) = (Rc::clone(self), Rc::clone(&process));
            let (job_id, problem_id) = (job.job_id.clone(), job.problem_id.clone());
            self.platform.spawn(Box::pin(async move {
                let exit = exited.await;
                if let Some(ready) = adopted.take() {
                    inner.ended(&job_id, &problem_id, &ready, &process, exit.map(|_| ()));
                } else {
                    *end.borrow_mut() = Some(exit);
                }
            }));
        }
        let platform = Rc::clone(&self.platform);
        let settle = self.timing.settle_ms;
        let mut startup = Startup::new(
            Rc::clone(&process),
            Rc::clone(&settings),
            platform,
            settle,
            since,
        )
        .await?;
        loop {
            let exit = end.borrow_mut().take();
            let list = async |regions: &[String]| self.stacks(&process, regions).await;
            let started = startup.look(exit.as_ref(), list).await?;
            let progress = startup.progress();
            self.progress
                .borrow_mut()
                .insert(job.job_id.clone(), progress);
            if let Some(started) = started {
                let ready = Ready {
                    access: access(&process, &started, &settings)?,
                    regions: started.regions,
                };
                process.mark_ready(&ready)?;
                let ready = Rc::new(ready);
                let running = Rc::clone(&ready);
                self.running
                    .borrow_mut()
                    .insert(job.job_id.clone(), running);
                match end.borrow_mut().take() {
                    // It ended while its readiness was being noted.
                    Some(exit) => {
                        self.ended(
                            &job.job_id,
                            &job.problem_id,
                            &ready,
                            &process,
                            exit.map(|_| ()),
                        );
                    }
                    None => adopted.set(Some(ready)),
                }
                return Ok(());
            }
            self.platform.sleep(self.timing.poll_ms).await;
        }
    }

    /// An application that ended although nobody stopped it.
    fn ended(
        &self,
        job_id: &str,
        problem_id: &str,
        ready: &Rc<Ready>,
        process: &ApplicationProcess,
        end: Result<()>,
    ) {
        if let Err(error) = end {
            self.platform.log(&format!("{problem_id}: {error}"));
        }
        let mut running = self.running.borrow_mut();
        let current = running.get(job_id);
        if current.is_some_and(|current| Rc::ptr_eq(current, ready)) {
            running.remove(job_id);
            self.platform.log(&format!(
                "{problem_id}: the application ended by itself. Restart it in the host console. Output: {}",
                process.log().display()
            ));
        }
    }

    /// Nothing of a failed start may keep running; its output stays for the organizer.
    async fn roll_back(&self, job: &Job, unit: Option<Unit>) -> Result<()> {
        self.process(job)?.stop().await?;
        if let Some(unit) = unit {
            unit.remove_containers().await?;
        }
        self.slots.borrow_mut().remove(&job.job_id);
        Ok(())
    }

    /// `None` for an application that does not use the simulator, or not yet.
    fn reader(&self, process: &ApplicationProcess) -> Result<Option<StackReader>> {
        match process.sdk_directory() {
            Some(directory) => reader(&directory, &self.platform),
            None => Ok(None),
        }
    }

    async fn stacks(
        &self,
        process: &ApplicationProcess,
        regions: &[String],
    ) -> Result<Vec<ReadStack>> {
        match self.reader(process)? {
            Some(reader) => reader.list(regions).await,
            None => Ok(Vec::new()),
        }
    }
}

fn access(
    process: &ApplicationProcess,
    started: &Started,
    settings: &Settings,
) -> Result<IndexMap<String, String>> {
    let mut access = IndexMap::new();
    let sdk = process.sdk_directory();
    if let Some(browser) = sdk.as_deref().and_then(browser_command) {
        let browser = browser.to_string_lossy().into_owned();
        access.insert(BROWSER_LABEL.to_owned(), browser);
    }
    let shared = started.shared.iter();
    access.extend(shared.map(|(label, line)| (label.clone(), line.clone())));
    for name in &settings.outputs {
        let Some(value) = output_value(&started.stacks, name) else {
            fail!("The application has no stack output {name}, which \"outputs\" names.");
        };
        access.insert(name.clone(), value.to_owned());
    }
    Ok(access)
}

#[async_trait(?Send)]
impl Applications for ApplicationEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.0.problems)
    }

    fn maximum_instances(&self, definition: &Definition) -> Result<usize> {
        Ok(Application::parse(definition)?.settings.instances)
    }

    /// What an organizer sees while the application starts.
    fn progress(&self, job: &Job) -> Option<String> {
        self.0.progress.borrow().get(&job.job_id).cloned()
    }

    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        let inner = &self.0;
        let settings = Application::parse(&job.definition)?.settings;
        let slot = inner.claim(job, settings.instances)?;
        let owned = RefCell::new(None);
        let started = inner.begin(job, slot, settings, &owned, retain).await;
        inner.progress.borrow_mut().remove(&job.job_id);
        let Err(cause) = started else {
            return Ok(());
        };
        if let Err(error) = inner.roll_back(job, owned.take()).await {
            fail!("{cause} Stopping it also failed ({error}); the next start stops it first.");
        }
        retain(None)?;
        Err(cause)
    }

    async fn recover(&self, job: &Job) -> Result<()> {
        let inner = &self.0;
        let slot = Unit::of(job)?.slot;
        inner.keep_slot(&mut inner.slots.borrow_mut(), job, slot);
        let process = inner.process(job)?;
        let ready = process.ready::<Ready>()?.map(Rc::new);
        let running = process.running().await;
        let Some(ready) = ready.filter(|_| running) else {
            fail!("The application does not run any more. Restart this environment.");
        };
        let adopted = Rc::clone(&ready);
        inner
            .running
            .borrow_mut()
            .insert(job.job_id.clone(), adopted);
        // A host that restarted is not the parent of the application, so it looks from time to
        // time.
        let (job_id, problem_id) = (job.job_id.clone(), job.problem_id.clone());
        let watched = Rc::clone(inner);
        inner.platform.spawn(Box::pin(async move {
            let current = |running: &HashMap<String, Rc<Ready>>| {
                let current = running.get(&job_id);
                current.is_some_and(|current| Rc::ptr_eq(current, &ready))
            };
            while current(&watched.running.borrow()) && process.running().await {
                watched.platform.sleep(watched.timing.watch_ms).await;
            }
            watched.ended(&job_id, &problem_id, &ready, &process, Ok(()));
        }));
        Ok(())
    }

    async fn stop(&self, job: &Job) -> Result<()> {
        let inner = &self.0;
        inner.running.borrow_mut().remove(&job.job_id);
        let process = inner.process(job)?;
        process.stop().await?;
        Unit::of(job)?.remove_containers().await?;
        process.remove()?;
        inner.processes.borrow_mut().remove(&job.job_id);
        inner.slots.borrow_mut().remove(&job.job_id);
        Ok(())
    }

    /// The CloudFormation events of all stacks in one timeline, also while the application starts.
    async fn deployment_logs(&self, job: &Job, options: &DeploymentLogOptions) -> Result<Value> {
        let none = json!({ "cursor": "", "entries": [] });
        if job.unit.is_none() {
            return Ok(none);
        }
        let process = self.0.process(job)?;
        let Some(reader) = self.0.reader(&process)? else {
            return Ok(none);
        };
        let ready = process.ready::<Ready>()?.unwrap_or_default();
        let events = reader.events(&reader.list(&ready.regions).await?).await?;
        stack_timeline(&job.job_id, &events, options)
    }
}

#[async_trait(?Send)]
impl Uncontained for ApplicationEngine {
    /// What participants get, while the application runs.
    fn access(&self, job: &Job) -> Option<IndexMap<String, String>> {
        let running = self.0.running.borrow();
        running.get(&job.job_id).map(|ready| ready.access.clone())
    }

    /// Judges one answer against the application as it is now.
    async fn verify(&self, job: &Job, answer: &str, check: Option<&str>) -> Result<Verdict> {
        let inner = &self.0;
        let application = Application::parse(&job.definition)?;
        let check_id = check.unwrap_or(SINGLE_CHECK);
        let ready = inner.running.borrow().get(&job.job_id).cloned();
        let Some(ready) = ready else {
            return Err(refuse_as(
                409,
                "This application is not running.",
                "not_running",
            ));
        };
        let Some(rule) = application.settings.checks.get(check_id) else {
            fail!("This check has no judge.");
        };
        let process = inner.process(job)?;
        let context = Context {
            problem_directory: &application.problem.problem_dir,
            check_id,
            team_id: &job.team_id,
            stacks: &inner.stacks(&process, &ready.regions).await?,
            sdk_directory: process.sdk_directory(),
            log: &|line| inner.platform.log(line),
            time_limit: TIME_LIMIT,
        };
        judge(rule, answer, &context).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A container engine that lists `containers` and fails as told.
    async fn asked(listing: &str, removal: &str, expected: bool) -> Result<bool> {
        let directory = tempfile::tempdir().expect("directory");
        let docker = directory.path().join("docker");
        let script = format!("#!/bin/sh\ncase $1 in ps) {listing};; *) {removal};; esac\n");
        // Linux runs no file that is still open for writing, and what another test starts at this
        // moment inherits all that is open here. So another process writes it.
        let source = directory.path().join("docker.source");
        fs::write(&source, script).expect("script");
        let mut install = std::process::Command::new("install");
        install.args(["-m", "700"]).args([&source, &docker]);
        assert!(install.status().expect("install").success());
        remove_containers(&docker.to_string_lossy(), "tenka-1", expected).await
    }

    #[tokio::test]
    async fn containers_that_nobody_can_list_do_not_count_as_removed() {
        const STOPPED: &str = "echo 'Cannot connect to the Docker daemon' >&2; exit 1";
        // An application on a machine without Docker has none.
        assert!(!asked(STOPPED, ":", false).await.expect("no engine"));
        assert!(
            !remove_containers("/nowhere/docker", "tenka-1", false)
                .await
                .expect("no command")
        );
        let unknown = asked(STOPPED, ":", true).await.unwrap_err().to_string();
        assert!(unknown.contains("Cannot connect"), "{unknown}");
        assert!(
            remove_containers("/nowhere/docker", "tenka-1", true)
                .await
                .is_err()
        );
        for expected in [false, true] {
            assert!(asked(":", "exit 1", expected).await.expect("none is left"));
            assert!(asked("echo c1", ":", expected).await.expect("removed"));
            assert!(asked("echo c1", "exit 1", expected).await.is_err());
        }
    }
}
