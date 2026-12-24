//! What an application's own files say about it: the command that starts it, and the
//! CloudFormation stacks its CDK program deploys. Nothing here runs the application.

use std::collections::VecDeque;
use std::fs::{self, FileType};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

use indexmap::IndexMap;
use regex::Regex;
use rustix::process::{Pid, test_kill_process};
use serde::Deserialize;
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};
use tenkacloud_files::io_fault;

use crate::pattern;

/// Directories that never hold an application's own definition files.
const SKIPPED: &[&str] = &["node_modules", ".git", ".venv"];
const MAX_DEPTH: usize = 8;
const MAX_DIRECTORIES: usize = 20_000;

const PACKAGE_RUNNERS: &[(&str, &str)] = &[
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
];

/// A `local` target line, not a `local := value` assignment.
static LOCAL_TARGET: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?m)^local[\t\v\f\r ]*::?(?:[^:=]|$)"));
static LOCK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:synth|read\.[0-9]+\.[0-9]+)\.lock$"));
static ENVIRONMENT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^aws://[^/]+/([a-z0-9-]+)$"));

pub struct StartCommand {
    pub command: Vec<String>,
    /// The file that declares it, for the organizer.
    pub file: &'static str,
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|error| io_fault(path, &error))
}

/// `make local` when the Makefile has a `local` target, else the package's `local` script.
pub fn start_command(directory: &Path) -> Result<Option<StartCommand>> {
    let makefiles = ["GNUmakefile", "makefile", "Makefile"];
    // `make` itself reads only the first of them.
    if let Some(file) = makefiles
        .into_iter()
        .find(|file| directory.join(file).exists())
        && LOCAL_TARGET.is_match(&read(&directory.join(file))?)
    {
        return Ok(Some(StartCommand {
            command: vec!["make".into(), "local".into()],
            file,
        }));
    }
    #[derive(Deserialize)]
    struct Package {
        #[serde(default)]
        scripts: IndexMap<String, String>,
    }
    let manifest = directory.join("package.json");
    if !manifest.exists() {
        return Ok(None);
    }
    let package: Package = match serde_json::from_str(&read(&manifest)?) {
        Ok(package) => package,
        Err(error) => fail!("Cannot read {}: {error}", manifest.display()),
    };
    if package.scripts.get("local").is_none_or(String::is_empty) {
        return Ok(None);
    }
    let runner = PACKAGE_RUNNERS
        .iter()
        .find(|(lock, _)| directory.join(lock).exists());
    let runner = runner.map_or("npm", |(_, runner)| runner);
    Ok(Some(StartCommand {
        command: vec![runner.into(), "run".into(), "local".into()],
        file: "package.json",
    }))
}

struct Entries {
    path: PathBuf,
    entries: Vec<(String, FileType)>,
}

impl Entries {
    /// A running application adds and removes directories while they are read.
    fn read(path: PathBuf) -> Self {
        let found = fs::read_dir(&path).into_iter().flatten().flatten();
        let entries = found.filter_map(|entry| {
            Some((
                entry.file_name().into_string().ok()?,
                entry.file_type().ok()?,
            ))
        });
        Self {
            entries: entries.collect(),
            path,
        }
    }

    fn has_file(&self, name: &str) -> bool {
        self.entries
            .iter()
            .any(|(entry, kind)| kind.is_file() && entry == name)
    }

    /// The CDK writes its version to a file named `cdk.out` beside the manifest.
    fn is_assembly(&self) -> bool {
        self.has_file("cdk.out") && self.has_file("manifest.json")
    }

    /// A CDK command that works holds a lock in its output, with its own process ID.
    fn is_held(&self) -> bool {
        self.entries.iter().any(|(name, kind)| {
            let lock = kind.is_file() && LOCK.is_match(name);
            lock && fs::read_to_string(self.path.join(name)).is_ok_and(|id| is_alive(&id))
        })
    }
}

/// A command that was killed leaves its lock behind; one of another user is still running.
fn is_alive(id: &str) -> bool {
    let pid = id.trim().parse().ok().filter(|id| *id > 0);
    pid.and_then(Pid::from_raw)
        .is_some_and(|pid| match test_kill_process(pid) {
            Ok(()) => true,
            Err(error) => error == rustix::io::Errno::PERM,
        })
}

/// Breadth first and bounded; links are not followed, so it stays inside the application.
fn visit(root: &Path, mut look: impl FnMut(&Entries)) {
    let mut queue = VecDeque::from([(root.to_owned(), 0)]);
    let mut queued = 1;
    while let Some((path, depth)) = queue.pop_front() {
        let found = Entries::read(path);
        look(&found);
        if depth == MAX_DEPTH || found.is_assembly() {
            continue;
        }
        for (name, kind) in &found.entries {
            if queued < MAX_DIRECTORIES && kind.is_dir() && !SKIPPED.contains(&name.as_str()) {
                queue.push_back((found.path.join(name), depth + 1));
                queued += 1;
            }
        }
    }
}

/// Where the application declares CDK programs, relative to its directory.
pub fn cdk_projects(directory: &Path) -> Vec<String> {
    let mut found = Vec::new();
    visit(directory, |entries| {
        if entries.has_file("cdk.json") {
            let path = entries.path.join("cdk.json");
            let relative = path.strip_prefix(directory).unwrap_or(&path);
            found.push(relative.to_string_lossy().into_owned());
        }
    });
    found.sort_by(|left, right| js::locale_compare(left, right));
    found
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyStack {
    pub name: String,
    /// Absent when the CDK program leaves the region to the deployment.
    pub region: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CdkOutput {
    /// Every stack of the programs that were synthesized for this start, however many there are.
    pub stacks: Vec<AssemblyStack>,
    /// A CDK command synthesizes or deploys now. It can be silent for minutes meanwhile.
    pub working: bool,
}

/// What the CDK programs of an application wrote at or after `since`, in Unix milliseconds;
/// older output is of another start.
pub fn cdk_output(directory: &Path, since: i64) -> CdkOutput {
    let mut stacks = IndexMap::new();
    let mut working = false;
    visit(directory, |entries| {
        working = working || entries.is_held();
        if entries.is_assembly() && written_at(&entries.path).is_some_and(|at| at >= since) {
            // The CDK is still writing what cannot be read; the next look sees the rest.
            let found = read_assembly(&entries.path).unwrap_or_default();
            stacks.extend(found.into_iter().map(|stack| (stack.name.clone(), stack)));
        }
    });
    CdkOutput {
        stacks: stacks.into_values().collect(),
        working,
    }
}

fn written_at(assembly: &Path) -> Option<i64> {
    let written = fs::metadata(assembly.join("manifest.json"))
        .ok()?
        .modified();
    let age = written.ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(age.as_millis()).ok()
}

fn read_assembly(directory: &Path) -> Option<Vec<AssemblyStack>> {
    #[derive(Deserialize)]
    struct Assembly {
        #[serde(default)]
        artifacts: IndexMap<String, Artifact>,
    }
    #[derive(Deserialize)]
    struct Artifact {
        #[serde(rename = "type")]
        kind: String,
        environment: Option<String>,
        #[serde(default)]
        properties: Properties,
    }
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Properties {
        stack_name: Option<String>,
        directory_name: Option<String>,
    }
    let manifest = fs::read_to_string(directory.join("manifest.json")).ok()?;
    let assembly: Assembly = serde_json::from_str(&manifest).ok()?;
    let mut stacks = Vec::new();
    for (id, artifact) in assembly.artifacts {
        let Properties {
            stack_name,
            directory_name,
        } = artifact.properties;
        match (artifact.kind.as_str(), directory_name) {
            // A CDK stage is an assembly of its own inside this one.
            ("cdk:cloud-assembly", Some(name)) => {
                stacks.extend(read_assembly(&directory.join(name))?);
            }
            ("aws:cloudformation:stack", _) => {
                let environment = artifact.environment.unwrap_or_default();
                let region = ENVIRONMENT
                    .captures(&environment)
                    .map(|it| it[1].to_owned());
                stacks.push(AssemblyStack {
                    name: stack_name.unwrap_or(id),
                    region: region.filter(|region| region != "unknown-region"),
                });
            }
            _ => {}
        }
    }
    Some(stacks)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;

    fn directory(files: &[(&str, &str)]) -> TempDir {
        let root = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = root.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        root
    }

    #[test]
    fn the_start_command_is_a_make_target_or_a_package_script() {
        const SCRIPT: &str = r#"{"scripts":{"local":"node serve.js"}}"#;
        for (files, expected) in [
            (vec![("Makefile", "a:\n\ttrue\nlocal:: a\n")], "make local"),
            (vec![("Makefile", "local:")], "make local"),
            // An assignment is no target, and `make` reads only the first file.
            (vec![("Makefile", "local := a\nlocal ::= b\n")], ""),
            (
                vec![
                    ("GNUmakefile", "a:\n"),
                    ("Makefile", "local:\n"),
                    ("package.json", SCRIPT),
                ],
                "npm run local",
            ),
            (
                vec![("package.json", SCRIPT), ("bun.lock", "")],
                "bun run local",
            ),
            (
                vec![("package.json", SCRIPT), ("pnpm-lock.yaml", "")],
                "pnpm run local",
            ),
            (vec![("package.json", r#"{"scripts":{"start":"a"}}"#)], ""),
            (vec![("package.json", "{}")], ""),
            (vec![], ""),
        ] {
            let root = directory(&files);
            let start = start_command(root.path()).unwrap();
            let command = start.map(|start| start.command.join(" "));
            assert_eq!(command.unwrap_or_default(), expected, "{files:?}");
        }
        let broken = directory(&[("package.json", "{")]);
        assert!(start_command(broken.path()).is_err());
    }

    #[test]
    fn projects_are_found_below_the_application_but_not_in_its_packages() {
        let root = directory(&[
            ("web/infra/cdk.json", "{}"),
            ("cdk.json", "{}"),
            ("node_modules/a/cdk.json", "{}"),
        ]);
        assert_eq!(
            cdk_projects(root.path()),
            ["cdk.json", "web/infra/cdk.json"]
        );
    }

    #[test]
    fn output_of_this_start_names_every_stack_of_every_stage() {
        let stack = |name: Option<&str>, environment: &str| {
            json!({
                "type": "aws:cloudformation:stack",
                "environment": environment,
                "properties": { "templateFile": "a.json", "stackName": name },
            })
        };
        let main = json!({ "artifacts": {
            "Tree": { "type": "cdk:tree", "properties": { "file": "tree.json" } },
            "Desk": stack(None, "aws://unknown-account/unknown-region"),
            "stage": { "type": "cdk:cloud-assembly", "properties": { "directoryName": "stage" } },
        }});
        let stage = json!({ "artifacts": {
            "Shop": stack(Some("shop-prod"), "aws://000000000000/eu-west-1"),
        }});
        let own = std::process::id().to_string();
        let root = directory(&[
            ("infra/cdk.out/cdk.out", "{}"),
            ("infra/cdk.out/manifest.json", &main.to_string()),
            ("infra/cdk.out/stage/manifest.json", &stage.to_string()),
            // Half written; the next look sees the rest.
            ("other/cdk.out/cdk.out", "{}"),
            ("other/cdk.out/manifest.json", "{\"artifacts\":"),
            ("other/cdk.out/read.1.1.lock", "2147483647"),
        ]);
        let named = |name: &str, region: Option<&str>| AssemblyStack {
            name: name.into(),
            region: region.map(str::to_owned),
        };
        let output = cdk_output(root.path(), 0);
        assert_eq!(
            output.stacks,
            [named("Desk", None), named("shop-prod", Some("eu-west-1"))]
        );
        // The process that wrote this lock does not run any more.
        assert!(!output.working);
        assert_eq!(cdk_output(root.path(), i64::MAX).stacks, []);

        fs::write(root.path().join("infra/cdk.out/synth.lock"), own).unwrap();
        assert!(cdk_output(root.path(), 0).working);
    }
}
