//! One application problem: its text and scoring, how it starts, and who judges its answers.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_catalog::{public_catalog_entry, public_metadata, read_metadata};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Problem, Runtime, organizer_problem_content};
use tenkacloud_core::{fail, js};
use tenkacloud_docker::{ContainerProblem, Scoring, judged_problem};
use tenkacloud_files::io_fault;

use crate::pattern;
use crate::source::start_command;

/// The key of the only check of a problem with `scoring.kind: "verify"`.
pub const SINGLE_CHECK: &str = "answer";
const MAX_TEXT: usize = 1000;
const MAX_LABEL: usize = 80;

/// `Stack.OutputKey`; neither part can contain a dot.
static OUTPUT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9-]*\.[A-Za-z0-9]+$"));
static VARIABLE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z_][A-Za-z0-9_]*$"));
static FILE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9._-]+$"));

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgainstOutput {
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByProgram {
    pub command: Vec<String>,
}

/// How one answer is judged: against a stack output, or by the organizer's own program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "a check needs either \"output\": \"Stack.OutputKey\" or \"command\": [\"program\"]"
)]
pub enum Judge {
    Output(AgainstOutput),
    Program(ByProgram),
}

/// An output line that participants see, found by a text that the line contains.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub label: String,
    pub line: String,
}

/// `application.json`: everything that the application's own files do not say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub version: u32,
    /// The application's own directory; in the file absolute or relative to that file.
    pub directory: PathBuf,
    /// In the file by default the `local` target of the application's Makefile, or the `local`
    /// script of its package.json.
    #[serde(default)]
    pub command: Vec<String>,
    /// `{name}` becomes the environment's own name and `{port}` a free port of this machine.
    #[serde(default)]
    pub environment: IndexMap<String, String>,
    /// Text of the output line that says the application is ready. Default: every stack of its
    /// CDK programs is deployed, and its start command only waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    #[serde(default = "an_hour")]
    pub start_timeout_minutes: u32,
    /// How many of them can run at the same time on this machine.
    #[serde(default = "one")]
    pub instances: usize,
    #[serde(default)]
    pub share: Vec<Share>,
    /// Stack outputs that participants see.
    #[serde(default)]
    pub outputs: Vec<String>,
    pub checks: IndexMap<String, Judge>,
}

fn an_hour() -> u32 {
    60
}

fn one() -> usize {
    1
}

fn text(value: &mut String, name: &str, max: usize) -> Result<()> {
    *value = js::trim(value).to_owned();
    if value.is_empty() || js::length(value) > max {
        fail!("{name} must be 1 to {max} characters");
    }
    Ok(())
}

fn output(value: &str, name: &str) -> Result<()> {
    if !OUTPUT.is_match(value) {
        fail!("{name} must be \"Stack.OutputKey\", not {}", json!(value));
    }
    Ok(())
}

fn program(command: &mut [String], name: &str) -> Result<()> {
    if command.is_empty() {
        fail!("{name} must name a program");
    }
    command
        .iter_mut()
        .try_for_each(|part| text(part, name, MAX_TEXT))
}

impl Settings {
    fn check(&mut self) -> Result<()> {
        if self.version != 1 {
            fail!("version must be 1");
        }
        let names = self.environment.keys();
        if let Some(name) = names.into_iter().find(|name| !VARIABLE.is_match(name)) {
            fail!("environment has an invalid variable name: {}", json!(name));
        }
        if let Some(ready) = &mut self.ready {
            text(ready, "ready", MAX_TEXT)?;
        }
        if !(1..=240).contains(&self.start_timeout_minutes) {
            fail!("startTimeoutMinutes must be 1 to 240");
        }
        if !(1..=40).contains(&self.instances) {
            fail!("instances must be 1 to 40");
        }
        for share in &mut self.share {
            text(&mut share.label, "share.label", MAX_LABEL)?;
            text(&mut share.line, "share.line", MAX_TEXT)?;
        }
        for name in &self.outputs {
            output(name, "outputs")?;
        }
        for (id, judge) in &mut self.checks {
            match judge {
                Judge::Output(rule) => output(&rule.output, &format!("checks.{id}.output"))?,
                Judge::Program(rule) => {
                    program(&mut rule.command, &format!("checks.{id}.command"))?;
                }
            }
        }
        Ok(())
    }

    fn read(problem_directory: &Path, entry: &str) -> Result<Self> {
        let path = problem_directory.join(entry);
        let named = path.display();
        let content = std::fs::read_to_string(&path).map_err(|error| io_fault(&path, &error))?;
        let raw: Value = match serde_json::from_str(&content) {
            Ok(raw) => raw,
            Err(error) => fail!("Cannot read {named}: {error}"),
        };
        let commanded = raw.get("command").is_some();
        let mut settings: Self = match serde_json::from_value(raw) {
            Ok(settings) => settings,
            Err(error) => fail!("{named}: {error}"),
        };
        if let Err(error) = settings.check() {
            fail!("{named}: {error}");
        }
        let directory = problem_directory.join(&settings.directory);
        if !directory.is_dir() {
            fail!(
                "{named}: the application's directory does not exist: {}",
                directory.display()
            );
        }
        if commanded {
            if let Err(error) = program(&mut settings.command, "command") {
                fail!("{named}: {error}");
            }
        } else if let Some(found) = start_command(&directory)? {
            settings.command = found.command;
        } else {
            fail!(
                "{named}: {} has no \"local\" target in a Makefile and no \"local\" script in a package.json. Name the command that starts it in \"command\".",
                directory.display()
            );
        }
        let real = directory.canonicalize();
        settings.directory = real.map_err(|error| io_fault(&directory, &error))?;
        Ok(settings)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Application {
    kind: String,
    pub problem: ContainerProblem,
    #[serde(rename = "application")]
    pub settings: Settings,
}

impl Application {
    pub fn parse(definition: &str) -> Result<Self> {
        let saved: Self = serde_json::from_str(definition)?;
        if saved.kind != "application" {
            fail!("Not a pinned application problem.");
        }
        Ok(saved)
    }

    /// Every scored check needs exactly one judge; a forgotten one would only show during the
    /// event.
    fn assert_judges(&self) -> Result<()> {
        let scored: Vec<&str> = match &self.problem.scoring {
            Scoring::Verify { .. } => vec![SINGLE_CHECK],
            Scoring::MultiVerify { checks, .. } => {
                checks.iter().map(|check| check.id.as_str()).collect()
            }
        };
        let judged: Vec<&str> = self.settings.checks.keys().map(String::as_str).collect();
        let without = |some: &[&str], others: &[&str]| {
            let others: HashSet<_> = others.iter().collect();
            let left: Vec<_> = some
                .iter()
                .filter(|id| !others.contains(id))
                .copied()
                .collect();
            left.join(", ")
        };
        let (missing, unknown) = (without(&scored, &judged), without(&judged, &scored));
        if missing.is_empty() && unknown.is_empty() {
            return Ok(());
        }
        let shown = |ids: String| if ids.is_empty() { "none".into() } else { ids };
        fail!(
            "{}: \"checks\" must judge exactly the scored checks (missing: {}; not scored: {}).",
            self.problem.problem_dir.display(),
            shown(missing),
            shown(unknown)
        )
    }
}

fn runtime<'a>(metadata: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    metadata.get("runtime")?.get(name)?.as_str()
}

/// Whether a directory is an application problem, not an application.
pub fn is_application_problem(directory: &Path) -> Result<bool> {
    if !directory.join("metadata.json").exists() {
        return Ok(false);
    }
    Ok(runtime(&read_metadata(directory)?, "engine") == Some("application"))
}

/// One application problem, pinned as it is when the event is created.
pub fn load_application_problem(path: &Path) -> Result<Problem> {
    let directory = path.canonicalize();
    let directory = directory.map_err(|error| io_fault(path, &error))?;
    let shown = directory.display();
    let metadata = read_metadata(&directory)?;
    let id = metadata.get("id").and_then(Value::as_str);
    if id.is_none() || id != directory.file_name().and_then(|name| name.to_str()) {
        fail!("{shown}: the directory must have the problem's id as its name.");
    }
    if runtime(&metadata, "provider") != Some("aws")
        || runtime(&metadata, "engine") != Some("application")
    {
        fail!("{shown}: runtime must be provider \"aws\", engine \"application\".");
    }
    let Some(entry) = runtime(&metadata, "entry").filter(|entry| FILE.is_match(entry)) else {
        fail!("{shown}: runtime.entry must name a file of the problem directory.");
    };
    let application = Application {
        kind: "application".into(),
        problem: judged_problem(&directory, &metadata)?,
        settings: Settings::read(&directory, entry)?,
    };
    application.assert_judges()?;
    let ContainerProblem {
        problem_id, name, ..
    } = &application.problem;
    let shown_at = Path::new("/problems/challenges").join(problem_id);
    let catalog = metadata.clone();
    Ok(Problem {
        problem_id: problem_id.clone(),
        name: name.clone(),
        runtime: Some(Runtime::Application),
        public_catalog: Some(public_catalog_entry(&catalog, &shown_at)?),
        organizer_metadata: Some(public_metadata(&catalog, &shown_at)?.into()),
        organizer_content: organizer_problem_content(&metadata),
        skill_catalog: None,
        definition: serde_json::to_string(&application)?.into(),
        extra: Map::new(),
    })
}
