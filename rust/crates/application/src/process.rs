//! One start of an application: its process group and the private files this host keeps of it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::LazyLock;

use futures_util::FutureExt;
use futures_util::future::{LocalBoxFuture, Shared};
use indexmap::IndexMap;
use regex::Regex;
use rustix::process::{Pid, Signal, kill_process_group, setsid};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{io_fault, lstat};
use tokio::process::Command;

use crate::pattern;

/// Which signal ends an application, and how many milliseconds it gets to end.
pub type StopSteps = [(Signal, i64); 3];
/// Ctrl+C first, as in a terminal: that is the end an application's own script handles.
pub const STOP_STEPS: StopSteps = [
    (Signal::INT, 90_000),
    (Signal::TERM, 30_000),
    (Signal::KILL, 10_000),
];
const STOP_POLL_MS: u64 = 200;

/// Settings of the host's own run that must not decide how the application runs.
static HOST_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:AWS_|TENKACLOUD_|MAKE(?:FLAGS|LEVEL|OVERRIDES)$|MFLAGS$|LOCAL_ARGS$)")
});
static TERMINAL_CONTROL: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\[[0-?]*[ -/]*[@-~]"));

/// Writes who it is, and then becomes the application: its identity is on disk before the
/// application's first instruction.
const LAUNCHER: &str =
    r#"LC_ALL=C TZ=UTC ps -o lstart= -p $$ > "$0/started" && echo $$ > "$0/pid" && exec "$@""#;

type Environment = BTreeMap<OsString, OsString>;

/// The organizer's environment without the host's settings. Real AWS credentials of this machine
/// stay out: an application that needs them must name them in its own settings.
fn application_environment(base: impl Iterator<Item = (OsString, OsString)>) -> Environment {
    let host_only = |name: &OsStr| name.to_str().is_some_and(|name| HOST_ONLY.is_match(name));
    let mut environment: Environment = base.filter(|(name, _)| !host_only(name)).collect();
    environment.extend(
        [
            ("AWS_CONFIG_FILE", "/dev/null"),
            ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
        ]
        .map(|(name, value)| (name.into(), value.into())),
    );
    environment
}

fn quoted(value: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut result = vec![b'\''];
    for byte in value.as_bytes() {
        match byte {
            b'\'' => result.extend(b"'\\''"),
            byte => result.push(*byte),
        }
    }
    result.push(b'\'');
    result
}

pub struct Launch<'a> {
    pub command: &'a [String],
    /// The application's own directory, which this host never writes to.
    pub directory: &'a Path,
    pub environment: &'a IndexMap<String, String>,
    pub simulator: Option<&'a [OsString]>,
}

/// How the start command ended, for a sentence such as "ended with exit code 2".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit(ExitStatus);

impl std::fmt::Display for Exit {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.0.code(), self.0.signal()) {
            (Some(code), _) => write!(out, "with exit code {code}"),
            (None, Some(signal)) => match signal {
                1 => out.write_str("on SIGHUP"),
                2 => out.write_str("on SIGINT"),
                9 => out.write_str("on SIGKILL"),
                15 => out.write_str("on SIGTERM"),
                signal => write!(out, "on signal {signal}"),
            },
            (None, None) => out.write_str("without a status"),
        }
    }
}

/// Settles when the start command ended and nothing that it started is left in its group.
pub type Exited = LocalBoxFuture<'static, Result<Exit>>;
/// The end of a group; every caller that asks for it meanwhile waits for the same one.
type Ending = Shared<LocalBoxFuture<'static, std::result::Result<(), Rc<str>>>>;

/// The processes that the start command runs now, and the processor time they used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Activity {
    /// Process IDs in ascending order; empty when nothing runs.
    pub members: Vec<u32>,
    pub cpu_ms: i64,
}

pub struct ApplicationProcess {
    directory: PathBuf,
    platform: Rc<dyn Platform>,
    steps: StopSteps,
    ending: RefCell<Option<Ending>>,
}

impl ApplicationProcess {
    pub fn new(directory: PathBuf, platform: Rc<dyn Platform>, steps: StopSteps) -> Self {
        Self {
            directory,
            platform,
            steps,
            ending: RefCell::default(),
        }
    }

    pub fn log(&self) -> PathBuf {
        self.directory.join("output.log")
    }

    fn write(&self, name: &str, mode: u32, content: &[u8]) -> Result<()> {
        let path = self.directory.join(name);
        let mut options = OpenOptions::new();
        let file = options
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&path);
        file.and_then(|mut file| file.write_all(content))
            .map_err(|error| io_fault(&path, &error))
    }

    /// The simulator under the name an application looks for. It starts the host's own simulator
    /// and notes the directory in which the application asks for the AWS SDK settings, because
    /// that directory leads to the application's stacks.
    fn write_simulator(&self, command: &[OsString]) -> Result<PathBuf> {
        const NAME: &str = "bin/tenkacloud-simulator";
        let bin = self.directory.join("bin");
        create_private(&bin)?;
        let mut script = br#"#!/bin/sh
note() {
  case $1 in /*) ;; *) set -- "$PWD/$1" ;; esac
  printf '%s\n' "$1" > "#
            .to_vec();
        script.extend(quoted(self.directory.join("sdk").as_os_str()));
        script.extend(
            br#"
}
previous=
for argument in "$@"; do
  case $previous in -aws-sdk-dir | --aws-sdk-dir) note "$argument" ;; esac
  case $argument in -aws-sdk-dir=* | --aws-sdk-dir=*) note "${argument#*=}" ;; esac
  previous=$argument
done
exec "#,
        );
        for word in command {
            script.extend(quoted(word));
            script.push(b' ');
        }
        script.extend(b"\"$@\"\n");
        self.write(NAME, 0o700, &script)?;
        Ok(self.directory.join(NAME))
    }

    fn environment(&self, launch: &Launch<'_>) -> Result<Environment> {
        let mut environment = application_environment(std::env::vars_os());
        if let Some(command) = launch.simulator {
            let simulator = self.write_simulator(command)?;
            let own = self.directory.join("bin");
            let path = environment
                .get(OsStr::new("PATH"))
                .cloned()
                .unwrap_or_default();
            let path = std::iter::once(own).chain(std::env::split_paths(&path));
            let path = std::env::join_paths(path);
            let path = path.map_err(|error| Fault::internal(error.to_string()))?;
            environment.insert("TENKA_SIMULATOR".into(), simulator.into());
            environment.insert("PATH".into(), path);
        }
        let own = launch.environment.iter();
        environment.extend(own.map(|(name, value)| (name.into(), value.into())));
        Ok(environment)
    }

    /// Runs in a session of its own, so Ctrl+C on the host reaches it only through `stop`.
    pub fn launch(self: &Rc<Self>, launch: &Launch<'_>) -> Result<Exited> {
        self.remove()?;
        create_private(&self.directory)?;
        let environment = self.environment(launch)?;
        let log = self.log();
        let mut options = OpenOptions::new();
        let output = options.append(true).create(true).mode(0o600).open(&log);
        let output = output.map_err(|error| io_fault(&log, &error))?;
        let errors = output.try_clone().map_err(|error| io_fault(&log, &error))?;
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", LAUNCHER])
            .arg(&self.directory)
            .args(launch.command)
            .current_dir(launch.directory)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors);
        #[expect(
            unsafe_code,
            reason = "between fork and exec only async-signal-safe system calls are made"
        )]
        // SAFETY: `setsid` and `signal` neither allocate nor take a lock.
        unsafe {
            command.pre_exec(|| {
                setsid()?;
                // A host that was started in the background ignores them, and a shell cannot
                // take back what it was started without.
                for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM] {
                    if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => fail!("The start command did not run: {error}"),
        };
        let Some(pid) = child.id().and_then(|id| Pid::from_raw(id.cast_signed())) else {
            fail!("The start command has no process ID.");
        };
        let process = Rc::clone(self);
        Ok(Box::pin(async move {
            let status = child.wait().await;
            process.end(pid).await?;
            match status {
                Ok(status) => Ok(Exit(status)),
                Err(error) => fail!("The start command was lost: {error}"),
            }
        }))
    }

    fn read(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.directory.join(name)).ok()?;
        Some(text.trim().to_owned()).filter(|text| !text.is_empty())
    }

    fn pid(&self) -> Option<Pid> {
        let id = self.read("pid")?.parse().ok()?;
        Pid::from_raw(id).filter(|_| id > 1)
    }

    /// The start command itself, not a later process that was given the same number.
    pub async fn running(&self) -> bool {
        let Some(pid) = self.pid() else {
            return false;
        };
        let id = pid.as_raw_pid().to_string();
        let Ok(output) = ps(&["-o", "lstart=,stat=", "-p", &id]).await else {
            return false;
        };
        let Some((started, state)) = output.trim().rsplit_once(char::is_whitespace) else {
            return false;
        };
        Some(started.trim()) == self.read("started").as_deref() && !state.starts_with('Z')
    }

    pub async fn activity(&self) -> Result<Activity> {
        match self.pid() {
            Some(pid) => group(pid).await,
            None => Ok(Activity::default()),
        }
    }

    /// The private directory of the AWS SDK settings, once the application asked for one.
    pub fn sdk_directory(&self) -> Option<PathBuf> {
        self.read("sdk").map(PathBuf::from)
    }

    pub fn mark_ready(&self, values: &impl Serialize) -> Result<()> {
        self.write("ready.json", 0o600, &serde_json::to_vec(values)?)
    }

    pub fn ready<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        let text = self.read("ready.json");
        Ok(text.map(|text| serde_json::from_str(&text)).transpose()?)
    }

    /// Ends the start command and everything in its process group.
    pub async fn stop(self: &Rc<Self>) -> Result<()> {
        let Some(pid) = self.pid() else {
            return Ok(());
        };
        let ending = self.ending.borrow().is_some();
        if !ending && !self.running().await {
            return Ok(());
        }
        self.end(pid).await
    }

    /// A group keeps its number while it has a member, so the signals reach no other program.
    async fn end(self: &Rc<Self>, pid: Pid) -> Result<()> {
        let ending = {
            let process = Rc::clone(self);
            let mut ending = self.ending.borrow_mut();
            let started = ending.get_or_insert_with(|| {
                let end = async move {
                    let ended = process.signal_until_gone(pid).await;
                    // One that failed can be asked for again.
                    process.ending.take();
                    ended.map_err(|error| error.to_string().into())
                };
                end.boxed_local().shared()
            });
            started.clone()
        };
        ending
            .await
            .map_err(|error| Fault::internal(error.to_string()))
    }

    async fn signal_until_gone(&self, pid: Pid) -> Result<()> {
        for (signal, wait) in self.steps {
            match kill_process_group(pid, signal) {
                Ok(()) => {}
                // The group has no process any more.
                Err(rustix::io::Errno::SRCH) => return Ok(()),
                // macOS answers so for a group in which only ended processes are left.
                Err(rustix::io::Errno::PERM) if group(pid).await?.members.is_empty() => {
                    return Ok(());
                }
                Err(error) => fail!("The application's processes cannot be stopped: {error}"),
            }
            let deadline = self.platform.now() + wait;
            while self.platform.now() < deadline {
                if group(pid).await?.members.is_empty() {
                    return Ok(());
                }
                self.platform.sleep(STOP_POLL_MS).await;
            }
        }
        fail!("The application did not stop. Stop its processes, then try again.")
    }

    /// Forgets everything of this start, its output included.
    pub fn remove(&self) -> Result<()> {
        if lstat(&self.directory)?.is_none() {
            return Ok(());
        }
        fs::remove_dir_all(&self.directory).map_err(|error| io_fault(&self.directory, &error))
    }
}

fn create_private(path: &Path) -> Result<()> {
    let created = DirBuilder::new().recursive(true).mode(0o700).create(path);
    created.map_err(|error| io_fault(path, &error))
}

async fn ps(arguments: &[&str]) -> Result<String> {
    let mut command = Command::new("ps");
    command
        .args(arguments)
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = match command.output().await {
        Ok(output) => output,
        Err(error) => fail!("The processes of this machine cannot be listed: {error}"),
    };
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn group(pid: Pid) -> Result<Activity> {
    let listed = ps(&["-A", "-o", "pgid=,pid=,stat=,time="]).await?;
    let mut activity = Activity::default();
    for line in listed.lines() {
        let mut fields = line.split_whitespace();
        let group = fields.next().and_then(|id| id.parse::<i32>().ok());
        let (Some(member), Some(state)) = (fields.next(), fields.next()) else {
            continue;
        };
        if group != Some(pid.as_raw_pid()) || state.starts_with('Z') {
            continue;
        }
        activity.members.extend(member.parse::<u32>());
        activity.cpu_ms += duration_ms(fields.next().unwrap_or_default());
    }
    activity.members.sort_unstable();
    Ok(activity)
}

/// Reads the times of `ps`: 1-02:03:04 on Linux, 3:04.56 on macOS.
fn duration_ms(text: &str) -> i64 {
    let (days, clock) = text.split_once('-').unwrap_or(("0", text));
    let number = |part: &str| part.parse::<f64>().unwrap_or(0.0);
    let seconds = clock
        .split(':')
        .fold(0.0, |total, part| total * 60.0 + number(part));
    ((number(days) * 86_400.0 + seconds) * 1000.0) as i64
}

/// Follows a log that another process writes, one complete line at a time.
pub struct LineReader {
    path: PathBuf,
    offset: u64,
    partial: Vec<u8>,
}

impl LineReader {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset: 0,
            partial: Vec::new(),
        }
    }

    pub fn read(&mut self) -> Result<Vec<String>> {
        let start = self.partial.len();
        let read = File::open(&self.path).and_then(|mut file| {
            file.seek(SeekFrom::Start(self.offset))?;
            file.read_to_end(&mut self.partial)
        });
        read.map_err(|error| io_fault(&self.path, &error))?;
        self.offset += (self.partial.len() - start) as u64;
        let end = self.partial.iter().rposition(|byte| *byte == b'\n');
        let rest = self.partial.split_off(end.map_or(0, |end| end + 1));
        let complete = std::mem::replace(&mut self.partial, rest);
        let text = String::from_utf8_lossy(&complete);
        Ok(text.lines().map(plain).collect())
    }
}

/// Without colors and control characters, which a program writes for a terminal.
fn plain(line: &str) -> String {
    let control = |character: char| character.is_ascii_control() && character != '\t';
    TERMINAL_CONTROL.replace_all(line, "").replace(control, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_credentials_and_the_hosts_own_settings_stay_out_of_the_application() {
        let base = [
            ("PATH", "/bin"),
            ("AWS_PROFILE", "production"),
            ("AWS_SECRET_ACCESS_KEY", "synthetic"),
            ("TENKACLOUD_KEY", "synthetic"),
            ("MAKEFLAGS", "-j4"),
            ("LOCAL_ARGS", "--application x"),
        ];
        let base = base.map(|(name, value)| (name.into(), value.into()));
        let environment = application_environment(base.into_iter());
        let expected = [
            ("AWS_CONFIG_FILE", "/dev/null"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
            ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
            ("PATH", "/bin"),
        ];
        assert_eq!(
            environment,
            expected
                .map(|(name, value)| (name.into(), value.into()))
                .into()
        );
    }

    #[test]
    fn processor_times_of_both_systems_are_read() {
        assert_eq!(duration_ms("1-02:03:04"), 93_784_000);
        assert_eq!(duration_ms("00:00:07"), 7_000);
        assert_eq!(duration_ms("3:04.50"), 184_500);
        assert_eq!(duration_ms(""), 0);
    }

    #[test]
    fn a_log_is_followed_by_complete_lines_without_terminal_controls() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("output.log");
        let mut lines = LineReader::new(path.clone());
        let mut file = File::create(&path).unwrap();
        file.write_all(b"one\r\n\x1b[1;32mtw").unwrap();
        assert_eq!(lines.read().unwrap(), ["one"]);
        assert_eq!(lines.read().unwrap(), [""; 0]);
        file.write_all("o\x1b[0m\t2\u{7}\n注".as_bytes()).unwrap();
        assert_eq!(lines.read().unwrap(), ["two\t2"]);
        file.write_all(b"\n").unwrap();
        assert_eq!(lines.read().unwrap(), ["注"]);
    }

    #[test]
    fn a_path_is_one_word_of_a_shell_script() {
        assert_eq!(quoted(OsStr::new("/a b/it's")), b"'/a b/it'\\''s'");
    }
}
