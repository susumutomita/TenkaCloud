//! A terminal of its own for each command, because an organizer's key goes nowhere else.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::{PATIENCE, Setup, io};

/// Runs the rest of the arguments with standard input as the controlling terminal.
const IN_TERMINAL: &str = "--in-terminal";

/// The command this process was started for, if [`Terminal::open`] started it.
pub fn requested() -> Option<impl Iterator<Item = OsString>> {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next()?;
    (first == IN_TERMINAL).then_some(arguments)
}

pub fn become_command(mut command: impl Iterator<Item = OsString>) -> Result<()> {
    rustix::process::setsid().map_err(io)?;
    rustix::process::ioctl_tiocsctty(std::io::stdin()).map_err(io)?;
    let program = command.next().unwrap_or_default();
    Err(io(Command::new(program).args(command).exec()))
}

/// The tested executable at work in a terminal.
pub struct Terminal {
    process: Child,
    input: File,
    shown: Arc<Mutex<String>>,
}

impl Terminal {
    pub fn open(setup: &Setup, arguments: &[&OsStr], environment: &[(&str, &str)]) -> Result<Self> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).map_err(io)?;
        grantpt(&master).map_err(io)?;
        unlockpt(&master).map_err(io)?;
        let name = ptsname(&master, Vec::new()).map_err(io)?;
        let mut slave = OpenOptions::new();
        let slave = slave.read(true).write(true);
        let slave = slave.open(OsStr::from_bytes(name.to_bytes())).map_err(io)?;
        let stdio = || slave.try_clone().map(Stdio::from).map_err(io);
        let process = setup
            .command(std::env::current_exe().map_err(io)?.as_os_str())
            .arg(IN_TERMINAL)
            .arg(&setup.binary)
            .args(arguments)
            .envs(environment.iter().copied())
            .stdin(stdio()?)
            .stdout(stdio()?)
            .stderr(stdio()?)
            .spawn()
            .map_err(io)?;
        let input = File::from(master.try_clone().map_err(io)?);
        let shown = Arc::<Mutex<String>>::default();
        let seen = Arc::clone(&shown);
        std::thread::spawn(move || {
            let mut master = File::from(master);
            let mut buffer = [0; 4096];
            // Linux ends a closed terminal with an error.
            while let Ok(read @ 1..) = master.read(&mut buffer) {
                if let Ok(mut seen) = seen.lock() {
                    seen.push_str(&String::from_utf8_lossy(&buffer[..read]));
                }
            }
        });
        Ok(Self {
            process,
            input,
            shown,
        })
    }

    pub async fn cancel_selection(&mut self) -> Result<()> {
        self.wait_for("Organization number").await?;
        let choices = self.shown();
        if !choices.contains("acme") || !choices.contains("company") {
            fail!("The operator cannot choose between existing organizations.");
        }
        self.input.write_all(b"\n").map_err(io)?;
        self.wait_for("Nothing was changed.").await?;
        if self.shown().contains("Organizer key (shown once)") {
            fail!("Cancelling the selection issued a key.");
        }
        Ok(())
    }

    /// Never include the transcript in a failure: it can hold a one-time key.
    pub async fn confirm_reset(&mut self, yes: bool) -> Result<()> {
        let prompt = "sign out all organizers?";
        let began = Instant::now();
        loop {
            if self.shown().contains(prompt) {
                break;
            }
            if self.process.try_wait().map_err(io)?.is_some() || began.elapsed() > PATIENCE {
                fail!("The reset did not ask for confirmation.");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.input
            .write_all(if yes { b"y\n" } else { b"n\n" })
            .map_err(io)?;
        loop {
            if let Some(status) = self.process.try_wait().map_err(io)? {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let shown = self.shown();
                if !status.success()
                    || shown.matches(prompt).count() != 1
                    || shown.contains("Organizer key (shown once)") != yes
                    || shown.contains("Nothing was changed.") == yes
                {
                    fail!("The reset did not respect the operator's choice.");
                }
                return Ok(());
            }
            if began.elapsed() > PATIENCE {
                fail!("The reset did not finish.");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn shown(&self) -> String {
        self.shown
            .lock()
            .map(|text| text.clone())
            .unwrap_or_default()
    }

    pub async fn wait_for(&mut self, text: &str) -> Result<()> {
        let began = Instant::now();
        while !self.shown().contains(text) {
            let ended = self.process.try_wait().map_err(io)?.is_some();
            // What it showed last may still be on its way.
            if ended {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if !self.shown().contains(text) && (ended || began.elapsed() > PATIENCE) {
                fail!("{text:?} was not shown in the private terminal.");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    pub fn after(&self, label: &str) -> Result<String> {
        let shown = self.shown();
        let rest = shown.split_once(label).map(|(_, rest)| rest);
        match rest.and_then(|rest| rest.split_whitespace().next()) {
            Some(word) => Ok(word.to_owned()),
            None => fail!("{label:?} was not shown."),
        }
    }

    pub fn ended(&mut self) -> Result<ExitStatus> {
        self.process.wait().map_err(io)
    }
}
