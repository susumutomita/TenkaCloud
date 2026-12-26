//! Holds a small competition on a built executable, as an organizer and two teams would:
//! create, deploy, start, solve, score, stop, restart, tear down, clear.
//!
//!     cargo run --example acceptance -- <tenkacloud> [options]
//!
//! The Battle is always played.
//!
//! - `--simulator <executable>` adds Hello World, an application and two problems with functions on
//!   that Simulator, and `--managed-simulator` on the release that the executable downloads.
//!   `--built-in-simulator` adds the same, without the application, on the one inside the executable.
//! - `--docker` adds an exercise on this machine's Docker.
//! - `--workerd <executable> --sqld <executable>` holds it on the Workers that the executable
//!   writes, instead of on the executable's own host. `--sqld <executable>` alone holds it on
//!   the executable as the shared service.
//! - `--service <console> <portal>` holds it on a service that somebody deployed, at these two
//!   addresses, instead of on the executable. `--aws-account <ID>` adds Hello World there.
//! - `--load <seconds>` only lets 100 people play at once, on a shared service first in one
//!   organization and then in two, and counts what that uses (Linux).

mod deployed;
mod event;
mod load;
mod local;
mod members;
mod parity;
mod platform;
#[path = "../../../oidc/tests/support/mod.rs"]
mod provider;
mod shared;
mod terminal;

use std::ffi::OsStr;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::task::LocalSet;

use crate::deployed::Deployed;
use crate::shared::Servers;

const PATIENCE: Duration = Duration::from_secs(300);

fn io(error: impl std::fmt::Display) -> Fault {
    Fault::internal(error.to_string())
}

enum Simulator {
    Off,
    /// The one inside the executable, which starts no applications yet.
    BuiltIn,
    /// The release that the executable downloads.
    Managed,
    Binary(PathBuf),
}

/// What to run, and where its state goes.
struct Setup {
    binary: PathBuf,
    home: tempfile::TempDir,
    simulator: Simulator,
    docker: bool,
    servers: Option<Servers>,
    deployed: Option<Deployed>,
    load: Option<Duration>,
}

impl Setup {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self> {
        let Some(binary) = arguments.next() else {
            fail!("Name the tenkacloud executable to test.")
        };
        let mut simulator = Simulator::Off;
        let mut docker = false;
        let (mut workerd, mut sqld, mut load) = (None, None, None);
        let (mut service, mut account) = (None, None);
        while let Some(argument) = arguments.next() {
            if argument == "--load" {
                let seconds = arguments.next().and_then(|seconds| seconds.parse().ok());
                let Some(seconds) = seconds else {
                    fail!("--load needs a number of seconds.");
                };
                load = Some(Duration::from_secs(seconds));
                continue;
            }
            if argument == "--service" {
                service = arguments.next().zip(arguments.next());
                if service.is_none() {
                    fail!("--service needs the addresses of the console and of the portal.");
                }
                continue;
            }
            if argument == "--aws-account" {
                account = arguments.next();
                if account.is_none() {
                    fail!("--aws-account needs an account ID.");
                }
                continue;
            }
            let mut executable = || match arguments.next() {
                Some(path) => std::path::absolute(path).map_err(io),
                None => fail!("{argument} needs an executable."),
            };
            match argument.as_str() {
                "--simulator" => simulator = Simulator::Binary(executable()?),
                "--managed-simulator" => simulator = Simulator::Managed,
                "--built-in-simulator" => simulator = Simulator::BuiltIn,
                "--docker" => docker = true,
                "--workerd" => workerd = Some(executable()?),
                "--sqld" => sqld = Some(executable()?),
                _ => fail!("Unknown option {argument}."),
            }
        }
        let servers = match (workerd, sqld) {
            (workerd, Some(sqld)) => Some(Servers { workerd, sqld }),
            (None, None) => None,
            (Some(_), None) => fail!("--workerd needs --sqld."),
        };
        if servers.is_some()
            && (docker || matches!(simulator, Simulator::Managed | Simulator::BuiltIn))
        {
            fail!("A shared service runs no Docker exercises, and downloads no Simulator.");
        }
        let local = servers.is_some() || docker || !matches!(simulator, Simulator::Off);
        let deployed = match service {
            Some(_) if local => fail!("A deployed service brings everything that it needs."),
            Some((admin, participant)) => Some(Deployed {
                admin,
                participant,
                account,
            }),
            None if account.is_some() => fail!("--aws-account belongs to --service."),
            None => None,
        };
        let private = Permissions::from_mode(0o700);
        let home = tempfile::Builder::new().permissions(private).tempdir();
        Ok(Self {
            binary: std::path::absolute(binary).map_err(io)?,
            home: home.map_err(io)?,
            simulator,
            docker,
            servers,
            deployed,
            load,
        })
    }

    fn simulated(&self) -> bool {
        !matches!(self.simulator, Simulator::Off)
    }

    /// Whether an application can start a Simulator for itself.
    fn applications(&self) -> bool {
        matches!(self.simulator, Simulator::Managed | Simulator::Binary(_))
    }

    /// Nothing of the caller's environment but how to find programs and leave the network.
    fn command(&self, program: &OsStr) -> Command {
        let mut command = Command::new(program);
        command.env_clear().current_dir(self.home.path());
        command.env("HOME", self.home.path());
        for name in [
            "PATH",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    fn run(&self, arguments: &[&OsStr]) -> Result<String> {
        let output = self
            .command(self.binary.as_os_str())
            .args(arguments)
            .output();
        Self::text(arguments, output.map_err(io)?)
    }
    /// The same while this process goes on, because the command needs it.
    async fn run_aside(
        &self,
        arguments: &[&OsStr],
        environment: &[(&str, &str)],
    ) -> Result<String> {
        let mut command = self.command(self.binary.as_os_str());
        command.args(arguments).envs(environment.iter().copied());
        let output = tokio::task::spawn_blocking(move || command.output()).await;
        Self::text(arguments, output.map_err(io)?.map_err(io)?)
    }
    fn text(arguments: &[&OsStr], output: std::process::Output) -> Result<String> {
        let text = String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
        if !output.status.success() {
            fail!("tenkacloud {arguments:?} failed: {text}");
        }
        Ok(text)
    }
}

async fn accept(setup: &Setup) -> Result<()> {
    if let Some(deployed) = &setup.deployed {
        return deployed.compete(setup.load).await;
    }
    if let Some(servers) = &setup.servers {
        return shared::compete(setup, servers).await;
    }
    let done = local::compete(setup).await;
    if done.is_err() {
        // Nothing of the test may outlive it; the failure itself is what gets reported.
        let _ = setup.run(&["down".as_ref()]);
    }
    done
}

fn main() -> ExitCode {
    let done = match terminal::requested() {
        Some(command) => terminal::become_command(command),
        None => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(io)
            .and_then(|runtime| {
                let setup = Setup::parse(std::env::args().skip(1))?;
                LocalSet::new().block_on(&runtime, accept(&setup))
            })
            .inspect(|()| println!("accepted")),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
