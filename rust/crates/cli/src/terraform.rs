//! Experimental: exercises that an organizer sets up with Terraform, `tenkacloud terraform …`.
//!
//! A reviewed bundle is copied into a private directory of one scope. Only the plan whose digest
//! the organizer approved is applied, and an apply is never repeated by itself. This is no sandbox:
//! a provider runs as the organizer.

mod bundle;

use std::fs::{self, DirBuilder, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_files::{Insecure, create_new, lstat, secure_directory};
use url::Url;

use crate::options::Arguments;
use crate::output::say;
use bundle::{CONFIGURATION, LOCK, MIRROR, read_bundle};

const USAGE: &str = "Usage: tenkacloud terraform digest|prepare|plan|apply|status. \
                     See docs/terraform-exercises.md in the repository.";
const PLAN: &str = "approved.tfplan";
/// Checks the installed providers against the reviewed lock file, before the plan and once more
/// before it is applied.
const INIT: [&str; 4] = ["init", "-input=false", "-lockfile=readonly", "-no-color"];
const SCOPE: [&str; 6] = ["root", "tenant", "event", "team", "problem", "generation"];
const PREPARE: [&str; 11] = [
    "root",
    "tenant",
    "event",
    "team",
    "problem",
    "generation",
    "bundle",
    "reviewed-sha",
    "binary",
    "binary-sha",
    "endpoint",
];
const APPLY: [&str; 7] = [
    "root",
    "tenant",
    "event",
    "team",
    "problem",
    "generation",
    "approve-plan",
];

/// Why a command ended. Terminals get shared, so it never holds a path, a secret or what a
/// provider said.
enum Refusal {
    Said(String),
    Failed,
}

type Outcome<T> = std::result::Result<T, Refusal>;

fn refuse<T>(message: &str) -> Outcome<T> {
    Err(Refusal::Said(message.to_owned()))
}

impl From<std::io::Error> for Refusal {
    fn from(_: std::io::Error) -> Self {
        Self::Failed
    }
}

impl From<serde_json::Error> for Refusal {
    fn from(_: serde_json::Error) -> Self {
        Self::Failed
    }
}

impl From<Fault> for Refusal {
    fn from(_: Fault) -> Self {
        Self::Failed
    }
}

impl From<Insecure> for Refusal {
    fn from(_: Insecure) -> Self {
        Self::Said("The state directory must be private, and no link may lead to it.".to_owned())
    }
}

/// What one state belongs to. The names only keep states apart; they give nobody any access.
#[derive(Serialize, Deserialize, PartialEq)]
struct Scope {
    tenant: String,
    event: String,
    team: String,
    problem: String,
    generation: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    Planning,
    Planned,
    PlanFailed,
    Applying,
    Applied,
    ApplyFailed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    scope: Scope,
    phase: Phase,
    bundle: String,
    binary: PathBuf,
    binary_sha: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    kintone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_sha: Option<String>,
    /// Who planned, so that nobody else applies it.
    #[serde(skip_serializing_if = "Option::is_none")]
    principal_sha: Option<String>,
}

/// Nothing else works on this scope while it exists. A process that dies leaves it behind, because
/// only a person can tell what became of its work.
struct Lock(PathBuf);

impl Lock {
    fn take(directory: &Path) -> Outcome<Self> {
        let path = directory.join("operation.lock");
        if create_new(&path).is_err() {
            return refuse(
                "Another command works on this scope, or one was interrupted. Find out which before you remove its operation.lock.",
            );
        }
        Ok(Self(path))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

type Environment<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn run(arguments: &[String], environment: Environment) -> Result<()> {
    execute(arguments, environment).map_err(|refusal| {
        Fault::internal(match refusal {
            Refusal::Said(message) => message,
            Refusal::Failed => "Terraform was refused or failed. Look into the private directory of the scope, and keep its state.".to_owned(),
        })
    })
}

fn execute(arguments: &[String], environment: Environment) -> Outcome<()> {
    let (command, rest) = match arguments.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => ("help", arguments),
    };
    let known: &'static [&'static str] = match command {
        "help" | "--help" => {
            say(USAGE);
            return Ok(());
        }
        "digest" => &["bundle"],
        "prepare" => &PREPARE,
        "plan" | "status" => &SCOPE,
        "apply" => &APPLY,
        _ => return refuse(USAGE),
    };
    let options = Arguments::parse(rest, known, &[]);
    let options = options.map_err(|error| Refusal::Said(error.to_string()))?;
    if known.iter().any(|name| options.all(name).len() > 1) {
        return refuse("Give every option once.");
    }
    let option = |name: &str| options.value(name).unwrap_or_default();
    if command == "digest" {
        say(read_bundle(Path::new(option("bundle")))?.digest);
        return Ok(());
    }

    let scope = Scope {
        tenant: name(option("tenant"))?,
        event: name(option("event"))?,
        team: name(option("team"))?,
        problem: name(option("problem"))?,
        generation: name(option("generation"))?,
    };
    let root = Path::new(option("root"));
    if !root.is_absolute() {
        return refuse("--root must be the absolute path of a private directory.");
    }
    let id = sha256_hex(&serde_json::to_string(&scope)?);
    let directory = root.join(&id);
    if command != "prepare" && lstat(&directory)?.is_none() {
        return refuse("Nothing is prepared for this scope.");
    }
    secure_directory(root)?;
    secure_directory(&directory)?;
    if command == "prepare" {
        let _lock = Lock::take(&directory)?;
        return prepare(&directory, scope, &options);
    }
    let read = || -> Outcome<Journal> {
        Ok(serde_json::from_slice(&regular(
            &directory.join("journal.json"),
        )?)?)
    };
    if command == "status" {
        let journal = read()?;
        let status = json!({
            "scopeId": id,
            "scope": journal.scope,
            "phase": journal.phase,
            "planSha": journal.plan_sha,
        });
        say(status);
        return Ok(());
    }
    let _lock = Lock::take(&directory)?;
    let journal = read()?;
    if journal.scope != scope {
        return refuse("This state belongs to another scope.");
    }
    let mut prepared = Prepared::verify(directory, journal, environment)?;
    if command == "plan" {
        prepared.plan()
    } else {
        prepared.apply(option("approve-plan"))
    }
}

fn name(value: &str) -> Outcome<String> {
    let known = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    let first = value
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric());
    if !first || value.len() > 64 || !value.bytes().all(known) {
        return refuse(
            "Name the whole scope: --tenant, --event, --team, --problem and --generation, each of up to 64 letters, digits, - and _.",
        );
    }
    Ok(value.to_owned())
}

/// Only an origin, so that nothing secret is kept as a part of the address.
fn origin(address: &str) -> Outcome<String> {
    let url = Url::parse(address).ok().filter(|url| {
        let plain = url.username().is_empty() && url.password().is_none();
        url.scheme() == "https"
            && plain
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    });
    match url {
        Some(url) => Ok(url.origin().ascii_serialization()),
        None => refuse("The endpoint must be the https:// origin of the tenant."),
    }
}

/// The content of a file that is no link.
fn regular(path: &Path) -> Outcome<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return refuse("A regular file is expected, not a link.");
    }
    Ok(fs::read(path)?)
}

fn digest(path: &Path) -> Outcome<String> {
    Ok(sha256_hex(regular(path)?))
}

fn write(path: &Path, content: &[u8]) -> Outcome<()> {
    std::io::Write::write_all(&mut create_new(path)?, content)?;
    Ok(())
}

fn save(directory: &Path, journal: &Journal) -> Outcome<()> {
    let next = directory.join("journal.next");
    write(&next, &serde_json::to_vec(journal)?)?;
    fs::rename(next, directory.join("journal.json"))?;
    Ok(())
}

/// Takes providers from the reviewed bundle only, never from a registry.
fn cli_configuration(bundle: &Path) -> Outcome<String> {
    let mirror = serde_json::to_string(&bundle.join(MIRROR))?;
    Ok(format!(
        "disable_checkpoint = true\nprovider_installation {{\n filesystem_mirror {{ path = {mirror} }}\n}}\n"
    ))
}

fn prepare(directory: &Path, scope: Scope, options: &Arguments) -> Outcome<()> {
    let option = |name: &str| options.value(name).unwrap_or_default();
    // Its own lock is the only thing in the directory of a new scope.
    if fs::read_dir(directory)?.count() != 1 {
        return refuse(
            "This scope is in use. An existing state is never taken over or overwritten.",
        );
    }
    let binary = PathBuf::from(option("binary"));
    if option("bundle").is_empty() || !binary.is_absolute() {
        return refuse("Name the reviewed --bundle, and --binary with its absolute path.");
    }
    let reviewed = read_bundle(Path::new(option("bundle")))?;
    if reviewed.digest != option("reviewed-sha") || digest(&binary)? != option("binary-sha") {
        return refuse(
            "--reviewed-sha or --binary-sha differs from what is there. Review it again.",
        );
    }
    let endpoint = if reviewed.kintone {
        Some(origin(option("endpoint"))?)
    } else {
        None
    };

    let bundle = directory.join("bundle");
    let work = directory.join("work");
    let private = |path: &Path| DirBuilder::new().recursive(true).mode(0o700).create(path);
    for path in [&bundle.join(MIRROR), &work, &directory.join("home")] {
        private(path)?;
    }
    for (name, content) in &reviewed.files {
        let target = bundle.join(name);
        if let Some(parent) = target.parent() {
            private(parent)?;
        }
        write(&target, content)?;
        // An unpacked mirror holds the providers themselves, which Terraform starts.
        if name.starts_with(MIRROR) && !name.ends_with(".zip") {
            fs::set_permissions(&target, Permissions::from_mode(0o700))?;
        }
        if [CONFIGURATION, LOCK].contains(&name.as_str()) {
            write(&work.join(name), content)?;
        }
    }
    write(
        &directory.join("terraform.rc"),
        cli_configuration(&bundle)?.as_bytes(),
    )?;
    let journal = Journal {
        scope,
        phase: Phase::Prepared,
        bundle: reviewed.digest,
        binary,
        binary_sha: option("binary-sha").to_owned(),
        endpoint,
        kintone: reviewed.kintone,
        plan_sha: None,
        principal_sha: None,
    };
    save(directory, &journal)?;
    say("Prepared this scope privately. Nothing was created outside of it.");
    Ok(())
}

/// A scope in which everything still is what was reviewed.
struct Prepared {
    directory: PathBuf,
    work: PathBuf,
    journal: Journal,
    environment: Vec<(&'static str, String)>,
    principal: Option<String>,
}

impl Prepared {
    fn verify(directory: PathBuf, journal: Journal, environment: Environment) -> Outcome<Self> {
        let bundle = directory.join("bundle");
        let work = directory.join("work");
        if digest(&journal.binary)? != journal.binary_sha
            || read_bundle(&bundle)?.digest != journal.bundle
            || regular(&directory.join("terraform.rc"))? != cli_configuration(&bundle)?.as_bytes()
        {
            return refuse("What was reviewed has changed.");
        }
        secure_directory(&work)?;
        for entry in fs::read_dir(&work)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let read =
                name.ends_with(".tf") || name.ends_with(".tf.json") || name.contains(".tfvars");
            if entry.file_type()?.is_symlink() || (read && name != CONFIGURATION) {
                return refuse(
                    "The working directory holds a link or a configuration nobody reviewed.",
                );
            }
        }
        for name in [CONFIGURATION, LOCK] {
            if regular(&work.join(name))? != regular(&bundle.join(name))? {
                return refuse("The working configuration has changed.");
            }
        }

        // Nothing of the organizer's own environment: no TF_* option, key of a cloud, proxy or PATH.
        let path = |path: PathBuf| path.to_string_lossy().into_owned();
        let mut variables = vec![
            ("HOME", path(directory.join("home"))),
            ("TF_CLI_CONFIG_FILE", path(directory.join("terraform.rc"))),
            ("TF_DATA_DIR", path(work.join(".terraform"))),
            ("TF_IN_AUTOMATION", "1".to_owned()),
            ("TF_INPUT", "0".to_owned()),
            ("CHECKPOINT_DISABLE", "1".to_owned()),
        ];
        let mut principal = None;
        if journal.kintone {
            let set = |name| environment(name).unwrap_or_default();
            let endpoint = origin(&set("KINTONE_BASE_URL"))?;
            let (user, password) = (set("KINTONE_USERNAME"), set("KINTONE_PASSWORD"));
            if Some(&endpoint) != journal.endpoint.as_ref()
                || user.is_empty()
                || password.is_empty()
            {
                return refuse(
                    "KINTONE_BASE_URL, KINTONE_USERNAME and KINTONE_PASSWORD must be those of the prepared endpoint.",
                );
            }
            principal = Some(sha256_hex(&user));
            variables.push(("KINTONE_BASE_URL", endpoint));
            variables.push(("KINTONE_USERNAME", user));
            variables.push(("KINTONE_PASSWORD", password));
        }
        Ok(Self {
            directory,
            work,
            journal,
            environment: variables,
            principal,
        })
    }

    fn enter(&mut self, phase: Phase) -> Outcome<()> {
        self.journal.phase = phase;
        save(&self.directory, &self.journal)
    }

    /// What Terraform says may hold secrets, so it goes to a private file.
    fn terraform(&self, arguments: &[&str]) -> Outcome<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let kind = arguments.first().copied().unwrap_or_default();
        let log = format!("diagnostic-{kind}-{}.log", now.as_nanos());
        let log = create_new(&self.work.join(log))?;
        let status = Command::new(&self.journal.binary)
            .args(arguments)
            .current_dir(&self.work)
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(Refusal::Failed)
        }
    }

    fn plan(&mut self) -> Outcome<()> {
        if !matches!(
            self.journal.phase,
            Phase::Prepared | Phase::Planned | Phase::PlanFailed
        ) {
            return refuse(
                "An apply was begun in this scope. Find out what became of it; it is not planned again.",
            );
        }
        self.journal.principal_sha.clone_from(&self.principal);
        self.journal.plan_sha = None;
        self.enter(Phase::Planning)?;
        let planned = self
            .terraform(&INIT)
            .and_then(|()| self.terraform(&["validate", "-no-color"]))
            .and_then(|()| {
                let out = format!("-out={PLAN}");
                self.terraform(&["plan", "-input=false", "-no-color", &out])
            })
            .and_then(|()| digest(&self.work.join(PLAN)));
        let Ok(plan) = planned else {
            self.enter(Phase::PlanFailed)?;
            return refuse(
                "The plan failed, and nothing was applied. Its diagnostics are in the private directory.",
            );
        };
        say(format_args!(
            "The plan is saved in the private directory. Review it there, then approve this SHA-256: {plan}"
        ));
        self.journal.plan_sha = Some(plan);
        self.enter(Phase::Planned)
    }

    fn apply(&mut self, approved: &str) -> Outcome<()> {
        let planned = self.journal.phase == Phase::Planned
            && self.journal.principal_sha == self.principal
            && self.journal.plan_sha.as_deref() == Some(approved);
        if !planned || digest(&self.work.join(PLAN))? != approved {
            return refuse(
                "--approve-plan must be the digest of the saved plan, which its author applies once.",
            );
        }
        self.enter(Phase::Applying)?;
        let applied = self
            .terraform(&INIT)
            .and_then(|()| self.terraform(&["apply", "-input=false", "-no-color", PLAN]));
        if applied.is_err() {
            self.enter(Phase::ApplyFailed)?;
            return refuse(
                "The apply failed, or its outcome is unknown. Keep the state, and do not try again before you know what exists.",
            );
        }
        self.enter(Phase::Applied)?;
        say("Applied the saved plan. Its state stays in the private directory.");
        Ok(())
    }
}
