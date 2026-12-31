//! The host's own Simulator process: started on a free loopback port and stopped with its whole
//! process group. An existing listener is never attached to, and never stopped.

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::rc::Rc;
use std::time::Duration;

use rustix::fs::{Access, access};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{Insecure, create_new, is_private_file, lstat, resolve, secure_directory};
use tokio::io::AsyncReadExt;
use tokio::process::{ChildStdout, Command};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::local::battle_runtime::BattleRuntime;
use crate::local::stop::Stop;
use crate::settings::{SimulatorSettings, SimulatorToken};

const NOT_STARTED: &str = "TenkaCloudSimulator could not start. Check the free space and the permissions of the data directory. No other Simulator was used, and no real AWS; its output is withheld, because it can name credentials.";
const REGION: &str = "ap-northeast-1";
const POLL: Duration = Duration::from_millis(25);
const MAX_LINE: usize = 128;

/// How the direct child ended. Neither is known when it could not be observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl From<Option<ExitStatus>> for Exit {
    fn from(status: Option<ExitStatus>) -> Self {
        Self {
            code: status.and_then(|status| status.code()),
            signal: status.and_then(|status| status.signal()),
        }
    }
}

pub struct Launch<'a> {
    pub binary: &'a Path,
    pub data_directory: &'a Path,
    /// The directory with what virtual machines are made of. Without it there are none.
    pub battle_bundle: Option<&'a Path>,
    /// Replaces the usual wait for readiness.
    pub startup: Option<Duration>,
}

pub struct ManagedSimulator {
    settings: SimulatorSettings,
    group: Pid,
    exit: watch::Receiver<Option<Exit>>,
    output: JoinHandle<()>,
    with_machines: bool,
}

/// Checks the retained state and token without changing them, and creates an empty private
/// database: SQLite would create it with the mode the umask happens to allow.
fn prepare_state(directory: &Path) -> Result<()> {
    secure_directory(directory).map_err(|reason| {
        Fault::internal(match reason {
            Insecure::Linked | Insecure::Replaceable => {
                "The Simulator data path must contain safe directories without symlinks."
            }
            Insecure::Shared => {
                "The Simulator needs an owner-only simulator data directory, without symlinks. Check its ownership and permissions; retained state and tokens were not changed."
            }
            Insecure::Other => PREPARATION,
        })
    })?;
    // Operating-system errors name files of this machine, so they are not repeated.
    let hidden = |_| Fault::internal(PREPARATION);
    let database = directory.join("practice.db");
    for path in [&database, &directory.join("simulator-token")] {
        let stat = lstat(path).map_err(hidden)?;
        if stat.is_some_and(|stat| !is_private_file(&stat)) {
            fail!(
                "The Simulator state and token must be private, owned regular files without links. Retained files were not changed."
            );
        }
    }
    match create_new(&database) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => fail!("{PREPARATION}"),
        _ => Ok(()),
    }
}

const PREPARATION: &str = "Cannot prepare the private Simulator data directory. Check host data directory ownership and permissions.";

/// Only an exact numeric loopback address is a readiness line.
fn endpoint(line: &[u8]) -> Option<String> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let port = line.strip_prefix(b"AWS simulation endpoint http://127.0.0.1:")?;
    let port = std::str::from_utf8(port).ok()?;
    let digits = port.bytes().all(|byte| byte.is_ascii_digit()) && !port.starts_with('0');
    let port: u16 = port.parse().ok().filter(|_| digits)?;
    Some(format!("http://127.0.0.1:{port}"))
}

/// Reports the first readiness line and keeps draining the output until it ends.
async fn read_output(mut stdout: ChildStdout, ready: oneshot::Sender<String>) {
    let mut ready = Some(ready);
    let mut line = Vec::new();
    let mut overlong = false;
    let mut buffer = [0; 4096];
    while let Ok(size @ 1..) = stdout.read(&mut buffer).await {
        for byte in &buffer[..size] {
            if *byte == b'\n' {
                let found = endpoint(&line).filter(|_| !overlong);
                if let Some(endpoint) = found
                    && let Some(ready) = ready.take()
                {
                    // Startup may have been given up meanwhile.
                    let _ = ready.send(endpoint);
                }
                line.clear();
                overlong = false;
            } else if line.len() == MAX_LINE {
                overlong = true;
            } else {
                line.push(*byte);
            }
        }
    }
}

impl ManagedSimulator {
    /// Returns once the Simulator accepts requests. A failed, timed-out or stopped startup leaves
    /// no process; retained state and token always stay. Must run inside a `LocalSet`.
    pub async fn start(
        launch: Launch<'_>,
        platform: &Rc<dyn Platform>,
        stop: &Stop,
    ) -> Result<Self> {
        Self::start_for(launch, platform, stop, crate::Backend::Go).await
    }

    pub async fn start_for(
        launch: Launch<'_>,
        platform: &Rc<dyn Platform>,
        stop: &Stop,
        owner: crate::Backend,
    ) -> Result<Self> {
        const CANCELLED: &str = "The start of TenkaCloudSimulator was cancelled.";
        if stop.requested() {
            fail!("{CANCELLED}");
        }
        let binary = resolve(launch.binary)?;
        if access(&binary, Access::EXEC_OK).is_err() {
            fail!(
                "The Simulator is missing or not executable: {}. Check --simulator-binary.",
                binary.display()
            );
        }
        let directory = resolve(launch.data_directory)?.join(owner.directory());
        prepare_state(&directory)?;
        let battle = launch
            .battle_bundle
            .map(|bundle| BattleRuntime::prepare(bundle, &directory, &**platform))
            .transpose()?;
        // With a bundle it first checks and unpacks that.
        let usual = Duration::from_secs(if battle.is_some() { 600 } else { 120 });
        let (simulator, ready) = Self::spawn(&binary, &directory, battle, platform)?;
        let mut exited = simulator.exit.clone();
        let failure = tokio::select! {
            biased;
            () = stop.wait() => CANCELLED,
            endpoint = ready => match endpoint {
                Ok(endpoint) => {
                    let mut simulator = simulator;
                    simulator.settings.endpoint = endpoint;
                    return Ok(simulator);
                }
                Err(_) => NOT_STARTED,
            },
            _ = exited.wait_for(Option::is_some) => NOT_STARTED,
            () = sleep(launch.startup.unwrap_or(usual)) => "TenkaCloudSimulator did not become ready in time and was stopped. Its state and token stay as they are. Try again when this computer is less busy.",
        };
        simulator.stop().await;
        fail!("{failure}")
    }

    fn spawn(
        binary: &Path,
        directory: &Path,
        battle: Option<BattleRuntime>,
        platform: &Rc<dyn Platform>,
    ) -> Result<(Self, oneshot::Receiver<String>)> {
        let state = directory.join("practice.db");
        let token = directory.join("simulator-token");
        let argument = |name: &str, path: &Path| {
            let mut argument = std::ffi::OsString::from(name);
            argument.push(path);
            argument
        };
        let mut command = Command::new(binary);
        command
            .arg("--listen=127.0.0.1:0")
            .arg(argument("--state=", &state))
            .arg(argument("--token-file=", &token))
            .env("CI", "1")
            // The Simulator's own start script takes these instead of the flags.
            .env("START_LISTEN", "127.0.0.1:0")
            .env("START_STATE", &state)
            .env("START_TOKEN_FILE", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        if let Some(battle) = &battle {
            command.arg(argument("--battle-runtime-config=", &battle.config));
        }
        let spawned = command.spawn();
        let child = spawned.ok().and_then(|mut child| {
            let group = Pid::from_raw(i32::try_from(child.id()?).ok()?)?;
            Some((group, child.stdout.take()?, child))
        });
        let Some((group, stdout, mut child)) = child else {
            if let Some(battle) = battle {
                battle.release(true, &**platform);
            }
            return Err(Fault::internal(NOT_STARTED));
        };
        let (ready, readiness) = oneshot::channel();
        let output = tokio::task::spawn_local(read_output(stdout, ready));
        let (ended, exit) = watch::channel(None);
        let with_machines = battle.is_some();
        let platform = Rc::clone(platform);
        tokio::task::spawn_local(async move {
            let status = child.wait().await.ok();
            if let Some(battle) = battle {
                battle.release(status.is_some_and(|status| status.success()), &*platform);
            }
            ended.send_replace(Some(status.into()));
        });
        let settings = SimulatorSettings {
            endpoint: String::new(),
            token: SimulatorToken::File(token),
            region: REGION.to_owned(),
            bootstrap: true,
            browser_only: false,
            authority: None,
        };
        let simulator = Self {
            settings,
            group,
            exit,
            output,
            with_machines,
        };
        Ok((simulator, readiness))
    }

    pub fn settings(&self) -> &SimulatorSettings {
        &self.settings
    }

    /// Resolves once the direct child has ended.
    pub async fn exited(&self) -> Exit {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(exit) => (*exit).unwrap_or(Exit::from(None)),
            Err(_) => Exit::from(None),
        }
    }

    /// Hosts with this Simulator until `stop`, or until the Simulator ends by itself. `run` drains
    /// once the stop that it is given is requested, and only then the Simulator stops.
    pub async fn host(&self, stop: &Stop, run: impl AsyncFnOnce(Stop) -> Result<()>) -> Result<()> {
        let (stopping, stopped) = Stop::channel();
        let mut hosting = Box::pin(run(stopped));
        let (finished, unexpected) = tokio::select! {
            biased;
            result = &mut hosting => (Some(result), false),
            () = stop.wait() => (None, false),
            _ = self.exited() => (None, true),
        };
        let result = match finished {
            Some(result) => result,
            None => {
                stopping.stop();
                hosting.await
            }
        };
        self.stop().await;
        result?;
        if unexpected {
            fail!(
                "TenkaCloudSimulator ended by itself, so the host stopped as well. Its state and token stay as they are, and nothing went to real AWS. Start TenkaCloud again."
            );
        }
        Ok(())
    }

    /// Asks the whole group to stop, then kills what remains of it.
    pub async fn stop(&self) {
        // One with virtual machines ends them first, and then says that they are gone.
        let (grace, confirmation) = if self.with_machines {
            (Duration::from_secs(30), Duration::from_secs(5))
        } else {
            (Duration::from_millis(500), Duration::from_millis(500))
        };
        let running = || test_kill_process_group(self.group).is_ok();
        // A group that has already ended needs no signal.
        let _ = kill_process_group(self.group, Signal::TERM);
        let ended = timeout(grace, async {
            while running() {
                sleep(POLL).await;
            }
        });
        if ended.await.is_err() {
            let _ = kill_process_group(self.group, Signal::KILL);
        }
        // Descendants could hold the output open even after the direct child has ended.
        self.output.abort();
        let _ = timeout(confirmation, self.exited()).await;
    }
}
