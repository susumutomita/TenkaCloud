//! One operation's access to the machine: bounded commands and the shared rule lock.

use std::sync::Arc;
use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::{Instant, timeout};

use crate::command::{Command, CommandFailure, CommandRunner};
use crate::host::HostView;

pub(crate) const TIMED_OUT: &str = "Competition network audit timed out.";

/// Commands, host state and the lock every rule change in this process shares.
pub(crate) struct System {
    pub commands: Arc<dyn CommandRunner>,
    pub host: Arc<dyn HostView>,
    /// Hook positions are read before they are used, so only one change may be in progress.
    hooks: Mutex<()>,
}

impl System {
    pub fn new(commands: Arc<dyn CommandRunner>, host: Arc<dyn HostView>) -> Self {
        Self {
            commands,
            host,
            hooks: Mutex::new(()),
        }
    }
}

/// Limits of one kind of command.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub timeout: Duration,
    pub output: usize,
}

/// Everything one operation does. After the deadline no further command starts, and a running one
/// is ended before the operation reports, so nothing changes rules behind the caller's back.
#[derive(Clone)]
pub(crate) struct Session {
    system: Arc<System>,
    deadline: Option<Instant>,
}

impl Session {
    pub fn new(system: Arc<System>, limit: Option<Duration>) -> Self {
        Self {
            system,
            deadline: limit.map(|limit| Instant::now() + limit),
        }
    }
    pub fn host(&self) -> &dyn HostView {
        self.system.host.as_ref()
    }
    fn remaining(&self, limit: Duration) -> Duration {
        self.deadline.map_or(limit, |deadline| {
            limit.min(deadline.saturating_duration_since(Instant::now()))
        })
    }
    pub fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
    pub async fn run(
        &self,
        program: &str,
        args: Vec<String>,
        input: Option<String>,
        limits: Limits,
    ) -> Result<String, CommandFailure> {
        let timeout = self.remaining(limits.timeout);
        if timeout.is_zero() {
            return Err(CommandFailure::new(TIMED_OUT));
        }
        let command = Command {
            program: program.to_owned(),
            args,
            input,
            timeout,
            max_output: limits.output,
            local_docker: program == "docker",
        };
        self.system.commands.run(&command).await
    }
    /// Serializes changes of the chains the guard and the VPN ingress share.
    pub async fn hook_lock(&self) -> Result<MutexGuard<'_, ()>> {
        let limit = self.remaining(Duration::from_secs(120));
        match timeout(limit, self.system.hooks.lock()).await {
            Ok(lock) => Ok(lock),
            Err(_) => fail!("Competition network hook ordering timed out."),
        }
    }
}

/// One failure that keeps the texts of its causes.
pub(crate) fn aggregate(message: &str, causes: &[Fault]) -> Fault {
    let causes: Vec<String> = causes.iter().map(ToString::to_string).collect();
    Fault::internal(format!("{message} ({})", causes.join("; ")))
}

/// Command arguments from borrowed parts.
macro_rules! argv {
    ($($part:expr),* $(,)?) => { vec![$(String::from($part)),*] };
}
pub(crate) use argv;
