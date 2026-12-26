//! Follows one start until the application is ready, or says what is wrong.

use std::path::PathBuf;
use std::rc::Rc;

use indexmap::{IndexMap, IndexSet};
use tenkacloud_cloud::ReadStack;
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{fail, js};

use crate::definition::Settings;
use crate::process::{Activity, ApplicationProcess, Exit, LineReader};
use crate::source::{CdkOutput, cdk_output, cdk_projects};

const MAX_QUOTE: usize = 500;
const MAX_PROGRESS_LINE: usize = 200;
/// A server that only waits uses far less than a tenth of one processor; a build uses far more.
const IDLE_CPU_SHARE: i64 = 10;
/// `ps` counts whole seconds on Linux.
const CPU_TOLERANCE_MS: i64 = 1_000;

/// The time since which nothing happened, and what the application looked like then.
struct Quiet {
    since: i64,
    members: Vec<u32>,
    statuses: Vec<String>,
    cpu_ms: i64,
}

pub struct Started {
    pub stacks: Vec<ReadStack>,
    pub regions: Vec<String>,
    /// Output lines that the organizer shares, by label.
    pub shared: IndexMap<String, String>,
}

pub struct Startup {
    process: Rc<ApplicationProcess>,
    settings: Rc<Settings>,
    platform: Rc<dyn Platform>,
    /// How long nothing may change before an application counts as only waiting.
    settle_ms: i64,
    /// CDK output from before this start belongs to another one.
    since: i64,
    deadline: i64,
    uses_cdk: bool,
    lines: LineReader,
    last: String,
    announced: bool,
    shared: IndexMap<String, String>,
    stacks: Vec<ReadStack>,
    cdk: CdkOutput,
    quiet: Quiet,
}

/// The files are read on another thread: a large application has thousands of directories.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => Ok(result),
        Err(error) => fail!("Reading the application's files failed: {error}"),
    }
}

impl Startup {
    pub async fn new(
        process: Rc<ApplicationProcess>,
        settings: Rc<Settings>,
        platform: Rc<dyn Platform>,
        settle_ms: i64,
        since: i64,
    ) -> Result<Self> {
        let directory = settings.directory.clone();
        let uses_cdk = aside(move || !cdk_projects(&directory).is_empty()).await?;
        let now = platform.now();
        Ok(Self {
            lines: LineReader::new(process.log()),
            deadline: now + i64::from(settings.start_timeout_minutes) * 60_000,
            quiet: Quiet {
                since: now,
                members: Vec::new(),
                statuses: Vec::new(),
                cpu_ms: 0,
            },
            process,
            settings,
            platform,
            settle_ms,
            since,
            uses_cdk,
            last: String::new(),
            announced: false,
            shared: IndexMap::new(),
            stacks: Vec::new(),
            cdk: CdkOutput::default(),
        })
    }

    /// One line for the organizer: how many stacks are deployed, and the application's own words.
    pub fn progress(&self) -> String {
        let last = js::truncate(&self.last, MAX_PROGRESS_LINE);
        // The application's own output says how many there will be, once it is written.
        if self.cdk.stacks.is_empty() {
            return last;
        }
        let (done, total) = self.count();
        format!("{done} / {total} stacks. {last}")
    }

    fn deployed(&self) -> impl Iterator<Item = &str> {
        let deployed = self.stacks.iter().filter(|stack| stack.deployed());
        deployed.map(|stack| stack.name.as_str())
    }

    fn count(&self) -> (usize, usize) {
        let expected = self.cdk.stacks.iter().map(|stack| &stack.name);
        let present = self.stacks.iter().map(|stack| &stack.name);
        let all: IndexSet<_> = expected.chain(present).collect();
        (self.deployed().count(), all.len())
    }

    fn missing(&self) -> Vec<&str> {
        let done: IndexSet<&str> = self.deployed().collect();
        let expected = self.cdk.stacks.iter().map(|stack| stack.name.as_str());
        expected.filter(|name| !done.contains(name)).collect()
    }

    fn regions(&self) -> Vec<String> {
        let regions = self
            .cdk
            .stacks
            .iter()
            .filter_map(|stack| stack.region.clone());
        regions.collect::<IndexSet<_>>().into_iter().collect()
    }

    /// Reads what is new. `None` means that the application is still starting.
    pub async fn look(
        &mut self,
        exit: Option<&Result<Exit>>,
        list: impl AsyncFnOnce(&[String]) -> Result<Vec<ReadStack>>,
    ) -> Result<Option<Started>> {
        let wrote = self.read_lines()?;
        if let Some(exit) = exit {
            fail!("{}", self.ended(exit));
        }
        let (directory, since) = (self.settings.directory.clone(), self.since);
        self.cdk = aside(move || cdk_output(&directory, since)).await?;
        // The simulator is not reachable yet, or no longer; the application's own end decides
        // then.
        self.stacks = list(&self.regions()).await.unwrap_or_default();
        let activity = self.process.activity().await?;
        self.note(wrote, activity);
        let ready = match self.settings.ready {
            Some(_) => self.announced,
            None => self.only_waits()?,
        };
        if ready {
            return Ok(Some(Started {
                regions: self.regions(),
                stacks: std::mem::take(&mut self.stacks),
                shared: std::mem::take(&mut self.shared),
            }));
        }
        if self.platform.now() >= self.deadline {
            fail!("{}", self.late());
        }
        Ok(None)
    }

    fn read_lines(&mut self) -> Result<bool> {
        let lines = self.lines.read()?;
        let Settings { ready, share, .. } = &*self.settings;
        for line in &lines {
            let line = js::trim(line);
            if line.is_empty() {
                continue;
            }
            line.clone_into(&mut self.last);
            self.announced |= ready.as_ref().is_some_and(|ready| line.contains(ready));
            for each in share.iter().filter(|each| line.contains(&each.line)) {
                self.shared.insert(each.label.clone(), line.to_owned());
            }
        }
        Ok(!lines.is_empty())
    }

    /// Anything that a command does while it still works restarts the quiet time.
    fn note(&mut self, wrote: bool, Activity { members, cpu_ms }: Activity) {
        let now = self.platform.now();
        let statuses: Vec<String> = self.stacks.iter().map(|it| it.status.clone()).collect();
        let quiet = &self.quiet;
        let allowed = (now - quiet.since) / IDLE_CPU_SHARE + CPU_TOLERANCE_MS;
        let changed = members != quiet.members || statuses != quiet.statuses;
        if wrote || changed || self.cdk.working || cpu_ms - quiet.cpu_ms > allowed {
            self.quiet = Quiet {
                since: now,
                members,
                statuses,
                cpu_ms,
            };
        }
    }

    /// Nothing happened for a while, and every stack is deployed, those of the application's own
    /// CDK output included. Without that output it is not known yet which stacks are to come.
    fn only_waits(&self) -> Result<bool> {
        if self.platform.now() - self.quiet.since < self.settle_ms {
            return Ok(false);
        }
        if let Some(broken) = self.stacks.iter().find(|stack| stack.failed()) {
            fail!(
                "The stack {} is {}. {}",
                broken.name,
                broken.status,
                self.output()
            );
        }
        if self.uses_cdk && self.cdk.stacks.is_empty() {
            return Ok(false);
        }
        let deployed = self.stacks.iter().all(ReadStack::deployed);
        Ok(!self.stacks.is_empty() && deployed && self.missing().is_empty())
    }

    fn command(&self) -> String {
        format!("\"{}\"", self.settings.command.join(" "))
    }

    fn output(&self) -> String {
        let last = match self.last.as_str() {
            "" => "none".to_owned(),
            last => js::truncate(last, MAX_QUOTE),
        };
        let log: PathBuf = self.process.log();
        format!("Last output: {last} Complete output: {}", log.display())
    }

    fn ended(&self, exit: &Result<Exit>) -> String {
        let end = match exit {
            Ok(exit) => exit.to_string(),
            Err(error) => format!("({error})"),
        };
        format!(
            "{} ended {end} before the application was ready. It must keep running while the application is used. {}",
            self.command(),
            self.output()
        )
    }

    fn late(&self) -> String {
        let (done, total) = self.count();
        let missing = self.missing();
        let missing = if self.uses_cdk && self.cdk.stacks.is_empty() {
            "; its CDK programs wrote no output inside the application".into()
        } else if missing.is_empty() {
            String::new()
        } else {
            format!("; missing: {}", missing.join(", "))
        };
        format!(
            "{} was not ready after {} minutes ({done} of {total} stacks deployed{missing}). In application.json, name the text of its last start message in \"ready\", or raise \"startTimeoutMinutes\". {}",
            self.command(),
            self.settings.start_timeout_minutes,
            self.output()
        )
    }
}
