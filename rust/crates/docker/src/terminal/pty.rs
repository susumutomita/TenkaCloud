//! A command on a pseudo-terminal of its own.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitStatus;

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use tokio::io::unix::AsyncFd;
use tokio::process::{Child, Command};

pub(super) struct Pty {
    master: AsyncFd<OwnedFd>,
    size: Cell<(u16, u16)>,
}

impl Pty {
    /// Starts `program` with the terminal as its whole standard input and output. It is not the
    /// session's controlling terminal: the only program that runs here is the Docker CLI.
    pub fn spawn(
        program: &str,
        args: &[OsString],
        environment: &BTreeMap<OsString, OsString>,
    ) -> io::Result<(Self, Child)> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .open(Path::new(std::ffi::OsStr::from_bytes(name.to_bytes())))?;
        fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;
        let pty = Self {
            master: watch(master)?,
            size: Cell::new((80, 24)),
        };
        pty.apply_size()?;
        let child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(environment)
            .env("TERM", "xterm-256color")
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave)
            .kill_on_drop(true)
            .spawn()?;
        Ok((pty, child))
    }

    fn apply_size(&self) -> io::Result<()> {
        let (cols, rows) = self.size.get();
        let size = Winsize {
            ws_col: cols,
            ws_row: rows,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        Ok(tcsetwinsize(self.master.get_ref(), size)?)
    }

    /// The command is told as well: nothing else signals a terminal without a foreground group.
    pub fn resize(&self, size: (u16, u16), child: &Child) -> io::Result<()> {
        if self.size.replace(size) == size {
            return Ok(());
        }
        self.apply_size()?;
        let pid = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        match pid {
            Some(pid) => Ok(kill_process(pid, Signal::WINCH)?),
            None => Ok(()),
        }
    }

    /// Zero bytes, or the error Linux gives instead, once the command has closed the terminal.
    pub async fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut ready = self.master.readable().await?;
            let read = |fd: &AsyncFd<OwnedFd>| Ok(rustix::io::read(fd.get_ref(), &mut *buffer)?);
            if let Ok(read) = ready.try_io(read) {
                return read;
            }
        }
    }

    pub async fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            let mut ready = self.master.writable().await?;
            let write = |fd: &AsyncFd<OwnedFd>| Ok(rustix::io::write(fd.get_ref(), bytes)?);
            if let Ok(written) = ready.try_io(write) {
                return written;
            }
        }
    }
}

#[expect(
    deprecated,
    reason = "sound here: an owned descriptor stays open and unchanged, which is all that `register` asks for"
)]
fn watch(master: OwnedFd) -> io::Result<AsyncFd<OwnedFd>> {
    AsyncFd::new(master)
}

/// The exit code, or `None` for a command that a signal ended.
pub(super) fn exit_code(status: io::Result<ExitStatus>) -> Option<i32> {
    status.ok().and_then(|status| status.code())
}
