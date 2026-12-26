//! Running Docker Compose. Its output may hold build logs and secrets, so only a short, reviewed
//! message ever leaves this module.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use indexmap::IndexMap;
use regex::Regex;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::io_fault;
use tenkacloud_network::DOCKER_SOCKET;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::{Instant, timeout, timeout_at};

use crate::pattern;
use crate::runtime_directory::no_variables;
use crate::unit::ComposeUnit;
use crate::writable::{COPIES, writers};

/// Compose reads every declared variable even when it only stops an environment.
const PLACEHOLDER: &str = "tenkacloud-local-exec";
const PROBE: Duration = Duration::from_secs(3);
const OPERATION: Duration = Duration::from_secs(10 * 60);
const QUERY: Duration = Duration::from_secs(60);
const TAIL: usize = 16 * 1024;
const MAX_OUTPUT: u64 = 1024 * 1024;
/// How the organizer chooses between the two ways to run Compose.
const CLI_CHOICE: &str = "TENKACLOUD_COMPOSE_CLI";

pub(crate) const DAEMON_UNAVAILABLE: &str = "Docker daemon is unavailable. Start Docker Desktop or Docker Engine, then retry the deployment from the host console.";

const UNAVAILABLE: &str = "Docker exercises are unavailable: the Docker CLI, Compose or daemon could not be reached. Native problems remain available. Install/start Docker, then restart the host at an agreed maintenance time to refresh this catalog.";

/// How Docker CLI generations, Docker Desktop and Compose v1 say that no daemon answers.
static NO_DAEMON: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        "(?i)cannot connect to the docker daemon|failed to connect to the docker api|is the docker daemon running|daemon is not running|error during connect",
    )
});
static NO_ADDRESSES: LazyLock<Regex> =
    LazyLock::new(|| pattern("(?i)all predefined address pools have been fully subnetted"));

/// Whether Docker's own commands need this variable of the host. A Compose file may expand every
/// variable that Compose is given, so it is given no other one, and reads none of these either.
pub(crate) fn inherited(name: &str) -> bool {
    const NAMES: [&str; 25] = [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        // How a daemon on another machine and a registry's password are reached.
        "SSH_AUTH_SOCK",
        "SSH_AGENT_PID",
        "DBUS_SESSION_BUS_ADDRESS",
        "GNUPGHOME",
        "PASSWORD_STORE_DIR",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "COMPOSE_HTTP_TIMEOUT",
        "COMPOSE_PARALLEL_LIMIT",
        CLI_CHOICE,
    ];
    let own = |prefix: &&str| name.starts_with(prefix);
    NAMES.contains(&name) || ["DOCKER_", "BUILDKIT_", "BUILDX_"].iter().any(own)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposeCli {
    Plugin,
    Standalone,
}

impl ComposeCli {
    pub fn program(self) -> &'static str {
        match self {
            Self::Plugin => "docker",
            Self::Standalone => "docker-compose",
        }
    }
    /// The arguments that select a unit's project, before the operation.
    pub fn project(self, unit: &ComposeUnit, directory: Option<&Path>) -> Result<Vec<OsString>> {
        let mut args: Vec<OsString> = Vec::new();
        if self == Self::Plugin {
            args.push("compose".into());
        }
        // A `.env` beside the problem would replace the defaults that were reviewed.
        args.extend(["--env-file".into(), self.no_variables(unit)?.into()]);
        args.extend(["-f".into(), unit.compose_path.clone().into()]);
        args.extend(["-p".into(), (&unit.compose_project_name).into()]);
        if let Some(directory) = directory {
            args.extend(["--project-directory".into(), directory.into()]);
        }
        Ok(args)
    }
    /// A file without variables. Compose 1 takes no device for one.
    fn no_variables(self, unit: &ComposeUnit) -> Result<PathBuf> {
        match self {
            Self::Plugin => Ok("/dev/null".into()),
            Self::Standalone => no_variables(&unit.compose_path),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposeAction {
    Up,
    Down,
    Stop,
    Restart,
}

impl ComposeAction {
    fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
    fn args(self) -> &'static [&'static str] {
        match self {
            // Without `--build`, a changed build context would run its old image.
            Self::Up => &["up", "-d", "--build"],
            Self::Down => &["down", "--volumes", "--remove-orphans"],
            Self::Stop => &["stop"],
            // `restart` would silently skip a container that no longer exists.
            Self::Restart => &["up", "-d", "--no-recreate"],
        }
    }
}

pub(crate) type Variables = IndexMap<String, String>;

/// Every name of the unit's secrets with one harmless value.
pub(crate) fn placeholders(unit: &ComposeUnit, value: &str) -> Variables {
    let named = |name: &String| (name.clone(), value.to_owned());
    unit.secret_env.iter().map(named).collect()
}

pub(crate) fn is_daemon_unavailable(fault: &Fault) -> bool {
    matches!(fault, Fault::Internal(message) if message == DAEMON_UNAVAILABLE)
}

/// The Docker commands of this host and the environment they inherit.
#[derive(Debug, Clone)]
pub struct DockerCli {
    environment: BTreeMap<OsString, OsString>,
}

impl DockerCli {
    pub fn native() -> Self {
        Self::with_environment(env::vars_os().collect())
    }

    pub(crate) fn with_environment(mut environment: BTreeMap<OsString, OsString>) -> Self {
        environment.retain(|name, _| name.to_str().is_some_and(inherited));
        Self { environment }
    }

    pub(crate) fn variable(&self, name: &str) -> Option<&OsStr> {
        self.environment
            .get(OsStr::new(name))
            .map(OsString::as_os_str)
    }

    fn command(&self, program: &str, args: impl IntoIterator<Item: AsRef<OsStr>>) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(&self.environment)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }

    /// The environment of a command about one unit.
    fn unit_command(
        &self,
        cli: ComposeCli,
        args: Vec<OsString>,
        unit: &ComposeUnit,
        variables: &Variables,
    ) -> Command {
        let mut command = self.command(cli.program(), args);
        command.envs(variables);
        unit_daemon(&mut command, unit);
        command
    }

    async fn succeeds(&self, program: &str, args: &[&str], deadline: Instant) -> bool {
        let mut command = self.command(program, args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let status = timeout_at(deadline, async { command.status().await });
        matches!(status.await, Ok(Ok(status)) if status.success())
    }

    async fn supports(&self, cli: ComposeCli, deadline: Instant) -> bool {
        let args: &[&str] = match cli {
            ComposeCli::Plugin => &["compose", "version"],
            ComposeCli::Standalone => &["version"],
        };
        self.succeeds(cli.program(), args, deadline).await
    }

    fn requested(&self) -> Result<Option<ComposeCli>> {
        let requested = self.variable(CLI_CHOICE);
        let requested = requested.map(OsStr::to_string_lossy).unwrap_or_default();
        match requested.split_whitespace().collect::<Vec<_>>()[..] {
            [] => Ok(None),
            ["docker", "compose"] => Ok(Some(ComposeCli::Plugin)),
            ["docker-compose"] => Ok(Some(ComposeCli::Standalone)),
            _ => {
                fail!("TENKACLOUD_COMPOSE_CLI must be either `docker compose` or `docker-compose`.")
            }
        }
    }

    async fn resolve_until(&self, deadline: impl Fn() -> Instant) -> Result<ComposeCli> {
        if let Some(cli) = self.requested()? {
            if self.supports(cli, deadline()).await {
                return Ok(cli);
            }
            let label = match cli {
                ComposeCli::Plugin => "docker compose",
                ComposeCli::Standalone => "docker-compose",
            };
            fail!("{label} was requested by TENKACLOUD_COMPOSE_CLI, but it is not available.");
        }
        for cli in [ComposeCli::Plugin, ComposeCli::Standalone] {
            if self.supports(cli, deadline()).await {
                return Ok(cli);
            }
        }
        fail!(
            "Docker Compose is required for local play. Install Docker Desktop / Engine with `docker compose`, or install the standalone `docker-compose` command."
        )
    }

    pub(crate) async fn compose_cli(&self) -> Result<ComposeCli> {
        self.resolve_until(|| Instant::now() + PROBE).await
    }

    /// Why container exercises cannot be offered. Reads only; all probes share three seconds, so
    /// that a host without Docker starts without a noticeable delay.
    pub async fn unavailable_reason(&self) -> Option<&'static str> {
        let deadline = Instant::now() + PROBE;
        let info = ["info", "--format", "{{.ServerVersion}}"];
        let available = self.resolve_until(|| deadline).await.is_ok()
            && self.succeeds("docker", &info, deadline).await;
        (!available).then_some(UNAVAILABLE)
    }

    /// Runs one operation of a unit's project and waits for its end.
    pub(crate) async fn run(
        &self,
        unit: &ComposeUnit,
        action: ComposeAction,
        variables: &Variables,
    ) -> Result<()> {
        let cli = self.compose_cli().await?;
        let mut args = cli.project(unit, Some(&unit.project_directory))?;
        args.extend(action.args().iter().map(OsString::from));
        let mut command = self.unit_command(cli, args, unit, variables);
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        let started = command.spawn();
        let mut child = started.map_err(|error| command_fault(cli.program(), &error))?;
        let stderr = child.stderr.take();
        let finished = async {
            let (tail, status) = tokio::join!(tail(stderr), child.wait());
            status.map(|status| (tail, status.code()))
        };
        let (tail, code) = match timeout(OPERATION, finished).await {
            Ok(finished) => finished.map_err(|error| command_fault(cli.program(), &error))?,
            Err(_) => {
                // Do not report the end of an operation that is still running.
                let killed = child.kill().await;
                killed.map_err(|error| command_fault(cli.program(), &error))?;
                (String::new(), None)
            }
        };
        if code == Some(0) {
            return Ok(());
        }
        if NO_DAEMON.is_match(&tail) {
            fail!("{DAEMON_UNAVAILABLE}");
        }
        if NO_ADDRESSES.is_match(&tail) {
            fail!(
                "Docker has no free network address pool. Stopping an environment preserves its network and unfinished work. Configure a non-overlapping --docker-network-pool for new environments, or explicitly retire completed environments. No unrelated networks or retained team data were removed."
            );
        }
        let code = code.map_or("null".to_owned(), |code| code.to_string());
        fail!(
            "Docker Compose {} failed (exit {code}). Inspect project {} on the host.",
            action.name(),
            unit.compose_project_name
        )
    }

    /// Empties the copies of a unit whose containers are gone. They ran as any user, whose files
    /// this host may not remove. A container may, and the image of one that wrote them is here.
    pub(crate) async fn empty_copies(&self, unit: &ComposeUnit) -> Result<()> {
        const INSIDE: &str = "/tenkacloud";
        let copies = unit.compose_path.with_file_name(COPIES);
        let fault = |error: std::io::Error| io_fault(&copies, &error);
        let mut targets = Vec::new();
        for entry in fs::read_dir(&copies).map_err(fault)? {
            targets.push(Path::new(INSIDE).join(entry.map_err(fault)?.file_name()));
        }
        let text = fs::read_to_string(&unit.compose_path)
            .map_err(|error| io_fault(&unit.compose_path, &error))?;
        for image in writers(&text, &copies, &unit.compose_project_name)? {
            let mut mount = copies.clone().into_os_string();
            mount.push(format!(":{INSIDE}"));
            let mut args: Vec<OsString> = ["run", "--rm", "--pull", "never"]
                .into_iter()
                .chain(["--network", "none", "--read-only", "--user", "0:0"])
                // It belongs to the problem, and needs no more than to remove files of anybody.
                .chain(["--cap-drop", "ALL", "--cap-add", "DAC_OVERRIDE"])
                .chain(["--cap-add", "FOWNER", "--security-opt", "no-new-privileges"])
                .chain(["--entrypoint", "rm", "--volume"])
                .map(OsString::from)
                .collect();
            args.extend([mount, image.into(), "-rf".into(), "--".into()]);
            args.extend(targets.iter().map(OsString::from));
            let mut command = self.command("docker", args);
            unit_daemon(&mut command, unit);
            command.stdout(Stdio::null()).stderr(Stdio::null());
            let removed = timeout(QUERY, async { command.status().await }).await;
            if matches!(removed, Ok(Ok(status)) if status.success()) {
                return Ok(());
            }
        }
        fail!("No container could remove what the environment wrote.")
    }

    /// Whether at least one container of the unit runs. A failed query is not "stopped": that
    /// would hide an environment that still holds a participant's work.
    pub(crate) async fn is_running(&self, unit: &ComposeUnit) -> Result<bool> {
        let cli = self.compose_cli().await?;
        let mut args = cli.project(unit, Some(&unit.project_directory))?;
        let query: &[&str] = match cli {
            ComposeCli::Plugin => &["ps", "--status", "running", "--quiet"],
            // Compose 1.29 filters by status only when it lists services.
            ComposeCli::Standalone => &["ps", "--services", "--filter", "status=running"],
        };
        args.extend(query.iter().map(OsString::from));
        let mut command = self.unit_command(cli, args, unit, &placeholders(unit, PLACEHOLDER));
        let output = timeout(QUERY, command.output()).await;
        let output = match output {
            Ok(output) => output.map_err(|error| command_fault(cli.program(), &error))?,
            Err(_) => fail!("{} did not answer in time.", cli.program()),
        };
        if !output.status.success() {
            return Err(query_fault(cli, unit, &output));
        }
        Ok(!output.stdout.trim_ascii().is_empty())
    }

    /// The CPU architecture of the machine that runs the containers, as the daemon reports it.
    pub(crate) async fn architecture(&self) -> Option<String> {
        let args = ["info", "--format", "{{.Architecture}}"].map(OsString::from);
        self.query("docker", &args, &self.environment).await
    }

    /// The bounded output of a read-only query, or `None` when it fails in any way.
    pub(crate) async fn query(
        &self,
        program: &str,
        args: &[OsString],
        environment: &BTreeMap<OsString, OsString>,
    ) -> Option<String> {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let answer = async {
            let mut child = command.spawn().ok()?;
            let mut output = Vec::new();
            let stdout = child.stdout.take()?;
            let mut stdout = stdout.take(MAX_OUTPUT + 1);
            stdout.read_to_end(&mut output).await.ok()?;
            let bounded = output.len() as u64 <= MAX_OUTPUT;
            let finished = bounded && child.wait().await.ok()?.success();
            finished.then(|| String::from_utf8(output).ok())?
        };
        timeout(Duration::from_secs(5), answer).await.ok()?
    }

    /// What a participant shell's own `docker` commands need, and nothing else this host knows.
    pub(crate) fn terminal_environment(&self, unit: &ComposeUnit) -> BTreeMap<OsString, OsString> {
        const INHERITED: [&str; 10] = [
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "XDG_RUNTIME_DIR",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
            "DOCKER_CERT_PATH",
            "DOCKER_TLS_VERIFY",
        ];
        let inherited = INHERITED.iter().filter_map(|name| {
            let value = self.variable(name)?;
            Some((OsString::from(name), value.to_owned()))
        });
        let mut environment: BTreeMap<OsString, OsString> = inherited.collect();
        for (name, value) in placeholders(unit, PLACEHOLDER) {
            environment.insert(name.into(), value.into());
        }
        if unit.isolated() {
            environment.insert("DOCKER_HOST".into(), DOCKER_SOCKET.into());
            environment.insert("DOCKER_CONTEXT".into(), "".into());
        }
        environment
    }
}

/// A guarded project must live in the daemon whose network this host controls.
fn unit_daemon(command: &mut Command, unit: &ComposeUnit) {
    if unit.isolated() {
        command
            .env("DOCKER_HOST", DOCKER_SOCKET)
            .env("DOCKER_CONTEXT", "");
    }
}

fn command_fault(program: &str, error: &std::io::Error) -> Fault {
    Fault::internal(format!("{program} could not be run: {error}"))
}

/// Only for the host terminal: the cause is at the end of what Compose wrote.
fn query_fault(cli: ComposeCli, unit: &ComposeUnit, output: &Output) -> Fault {
    const LINES: usize = 20;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if NO_DAEMON.is_match(&stderr) {
        return Fault::internal(DAEMON_UNAVAILABLE);
    }
    let lines: Vec<&str> = stderr.trim().lines().collect();
    let tail = lines[lines.len().saturating_sub(LINES)..].join("\n");
    let project = &unit.compose_project_name;
    Fault::internal(format!("{} ps for {project} failed\n{tail}", cli.program()))
}

/// The last part of a stream, read to its end so that the command never blocks on it.
async fn tail(stream: Option<impl AsyncRead + Unpin>) -> String {
    let Some(mut stream) = stream else {
        return String::new();
    };
    let mut tail = Vec::new();
    let mut buffer = [0_u8; 8192];
    while let Ok(read @ 1..) = stream.read(&mut buffer).await {
        tail.extend_from_slice(&buffer[..read]);
        let excess = tail.len().saturating_sub(TAIL);
        tail.drain(..excess);
    }
    String::from_utf8_lossy(&tail).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeDocker;

    fn unit(isolated: bool) -> ComposeUnit {
        let mut unit = ComposeUnit::sample("/run/tch-1.compose.yml");
        if isolated {
            unit.isolation_version = Some(1);
        }
        unit
    }

    #[tokio::test]
    async fn every_operation_names_the_file_project_and_directory_of_its_unit() {
        let docker = FakeDocker::new("");
        for (action, operation) in [
            (ComposeAction::Up, "up -d --build"),
            (ComposeAction::Down, "down --volumes --remove-orphans"),
            (ComposeAction::Stop, "stop"),
            (ComposeAction::Restart, "up -d --no-recreate"),
        ] {
            let secrets = placeholders(&unit(false), "s3cret");
            docker
                .cli()
                .run(&unit(false), action, &secrets)
                .await
                .unwrap();
            let expected = format!(
                "docker compose --env-file /dev/null -f /run/tch-1.compose.yml -p tch-1 --project-directory /problem/local {operation} [s3cret]"
            );
            assert_eq!(docker.calls().last().unwrap(), &expected);
        }
        assert!(
            docker
                .cli()
                .is_running(&unit(false))
                .await
                .is_ok_and(|running| !running)
        );
    }

    #[tokio::test]
    async fn a_container_of_the_environment_removes_what_another_user_wrote() {
        // Compose 1 built this image, so the name that Compose 2 gives is not here.
        let docker = FakeDocker::new("case \"$*\" in *tch-1-app*) exit 125;; esac");
        let directory = tempfile::tempdir().unwrap();
        let mut unit = unit(false);
        unit.compose_path = directory.path().join("tch-1.compose.yml");
        let copies = directory.path().join(COPIES);
        fs::create_dir_all(copies.join("0")).unwrap();
        let mount = format!("{}/0:/state", copies.display());
        let compose = |service: &str| format!("services: {{app: {{{service}}}}}");
        let written = compose(&format!("volumes: ['{mount}']"));
        fs::write(&unit.compose_path, written).unwrap();
        docker.cli().empty_copies(&unit).await.unwrap();
        let expected = |image: &str| {
            format!(
                "docker run --rm --pull never --network none --read-only --user 0:0 --cap-drop ALL --cap-add DAC_OVERRIDE \
                     --cap-add FOWNER --security-opt no-new-privileges --entrypoint rm --volume {}:/tenkacloud {image} -rf -- /tenkacloud/0 []",
                copies.display()
            )
        };
        assert_eq!(
            docker.calls(),
            [expected("tch-1-app"), expected("tch-1_app")]
        );
        fs::write(&unit.compose_path, compose("volumes: ['data:/state']")).unwrap();
        assert!(docker.cli().empty_copies(&unit).await.is_err());
        assert_eq!(docker.calls().len(), 2);
    }

    #[tokio::test]
    async fn compose_is_given_no_other_variable_of_this_host() {
        let docker = FakeDocker::new(
            "test -z \"$AWS_SECRET_ACCESS_KEY$PROBLEM_ROOT\" && test -n \"$HTTPS_PROXY\"",
        );
        docker.set("AWS_SECRET_ACCESS_KEY", "synthetic");
        docker.set("PROBLEM_ROOT", "/");
        docker.set("HTTPS_PROXY", "http://127.0.0.1:1");
        let (unit, none) = (unit(false), Variables::new());
        let cli = docker.cli();
        cli.run(&unit, ComposeAction::Up, &none).await.unwrap();
    }

    #[tokio::test]
    async fn a_failure_never_repeats_what_compose_printed() {
        for (stderr, message) in [
            (
                "FLAG=secret",
                "Docker Compose up failed (exit 3). Inspect project tch-1 on the host.",
            ),
            (
                "Cannot connect to the Docker daemon at unix://",
                DAEMON_UNAVAILABLE,
            ),
            (
                "all predefined address pools have been fully subnetted",
                "Docker has no free network address pool.",
            ),
        ] {
            let docker = FakeDocker::new(&format!(
                "case \"$*\" in *version) exit 0;; esac; echo '{stderr}' >&2; exit 3"
            ));
            let (cli, unit) = (docker.cli(), unit(false));
            let refused = cli.run(&unit, ComposeAction::Up, &Variables::new()).await;
            let refused = refused.unwrap_err();
            assert!(refused.to_string().starts_with(message), "{refused}");
            assert_eq!(
                is_daemon_unavailable(&refused),
                message == DAEMON_UNAVAILABLE
            );
            assert!(cli.is_running(&unit).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_guarded_unit_uses_only_the_local_daemon() {
        let docker = FakeDocker::new("echo \"$DOCKER_HOST,$DOCKER_CONTEXT\"");
        docker.set("DOCKER_HOST", "tcp://elsewhere");
        docker.set("DOCKER_CONTEXT", "elsewhere");
        let cli = docker.cli();
        assert!(cli.is_running(&unit(true)).await.unwrap());
        assert!(
            docker
                .calls()
                .last()
                .unwrap()
                .contains("ps --status running --quiet")
        );
        let environment = cli.terminal_environment(&unit(true));
        assert_eq!(environment[OsStr::new("DOCKER_HOST")], DOCKER_SOCKET);
        assert_eq!(environment[OsStr::new("FLAG_SEED")], PLACEHOLDER);
        docker.set("SECRET_OF_THIS_HOST", "x");
        let environment = docker.cli().terminal_environment(&unit(false));
        assert_eq!(environment[OsStr::new("DOCKER_CONTEXT")], "elsewhere");
        assert!(!environment.contains_key(OsStr::new("SECRET_OF_THIS_HOST")));
    }

    #[tokio::test]
    async fn the_standalone_command_is_a_fallback_unless_one_is_requested() {
        let docker = FakeDocker::new("case \"$1\" in compose) exit 1;; esac");
        docker.standalone("");
        let resolved = docker.cli().compose_cli().await.unwrap();
        assert_eq!(resolved, ComposeCli::Standalone);
        let directory = tempfile::tempdir().unwrap();
        let mut unit = unit(false);
        unit.compose_path = directory.path().join("tch-1.compose.yml");
        docker
            .cli()
            .run(&unit, ComposeAction::Stop, &Variables::new())
            .await
            .unwrap();
        let file = directory.path().join("compose.env");
        assert_eq!(std::fs::read(&file).unwrap(), b"");
        let expected = format!("docker-compose --env-file {} -f ", file.display());
        assert!(docker.calls().last().unwrap().starts_with(&expected));
        docker.cli().is_running(&unit).await.unwrap();
        let query = docker.calls().last().unwrap().clone();
        assert!(query.contains("ps --services --filter status=running"));
        for (requested, message) in [
            (" docker  compose ", "docker compose was requested"),
            ("podman", "must be either"),
        ] {
            docker.set("TENKACLOUD_COMPOSE_CLI", requested);
            let refused = docker.cli().compose_cli().await.unwrap_err();
            assert!(refused.to_string().contains(message), "{refused}");
        }
    }

    #[tokio::test]
    async fn availability_needs_compose_and_a_daemon_that_answers() {
        assert_eq!(FakeDocker::new("").cli().unavailable_reason().await, None);
        let stopped = FakeDocker::new("case \"$1\" in info) exit 1;; esac");
        assert_eq!(stopped.cli().unavailable_reason().await, Some(UNAVAILABLE));
        let started = Instant::now();
        let hanging = FakeDocker::new("exec sleep 30");
        assert_eq!(hanging.cli().unavailable_reason().await, Some(UNAVAILABLE));
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
