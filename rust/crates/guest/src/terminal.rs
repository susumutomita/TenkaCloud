//! Terminals of a machine: a login shell at one of its serial consoles.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::gone;
use crate::machine::Guest;

/// How many shells a machine has at the same time.
pub const CONSOLES: usize = 4;
/// How often the end of a shell is looked for.
const LOOK: Duration = Duration::from_secs(1);
const SHELL: &str = "/bin/sh";
const PATIENCE: Duration = Duration::from_secs(20);
/// What an earlier shell wrote last can still arrive for so long.
const QUIET: Duration = Duration::from_millis(100);

/// The user of a session, as the agent of Systems Manager creates it, and the shell of its own. The
/// console stays open all the time, because it forgets its size when nobody has it open.
fn login(console: usize) -> String {
    let unit = unit(console);
    format!(
        "set -e\n\
         id -u ssm-user >/dev/null 2>&1 || useradd -m -s /bin/bash ssm-user\n\
         umask 337\n\
         echo 'ssm-user ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/ssm-agent-users\n\
         systemctl stop {unit} 2>/dev/null || true\n\
         exec 3<>/dev/hvc{console}\n\
         stty sane cols 80 rows 24 <&3\n\
         exec systemd-run --quiet --wait --collect --unit={unit} \
         -p StandardInput=tty-force -p StandardOutput=tty -p StandardError=tty \
         -p TTYPath=/dev/hvc{console} -p KillSignal=SIGHUP -p TimeoutStopSec=5 -E TERM=xterm-256color \
         /usr/bin/setpriv --reuid=ssm-user --regid=ssm-user --init-groups --reset-env \
         /usr/bin/env -C /home/ssm-user LANG=C.UTF-8 /bin/bash -l\n"
    )
}

/// Gives the shell the last size that was wanted, once it is there and until it has ended.
async fn resize(guest: Rc<Guest>, console: usize, mut wanted: watch::Receiver<(u16, u16)>) {
    while wanted.changed().await.is_ok() {
        let (cols, rows) = *wanted.borrow_and_update();
        let size = format!(
            "for _ in $(seq 100); do\n\
             systemctl is-active --quiet {} && exec stty -F /dev/hvc{console} cols {cols} rows {rows}\n\
             sleep 0.2\n\
             done",
            unit(console)
        );
        // The shell goes on with the size that it has.
        let _ = guest.agent.run(SHELL, &["-c", &size], PATIENCE).await;
    }
}

fn unit(console: usize) -> String {
    format!("tenkacloud-terminal-{console}")
}

enum Asked {
    Input(String),
    Size(u16, u16),
    End,
}

pub struct Terminal {
    asked: mpsc::UnboundedSender<Asked>,
    /// Closed when nothing of the terminal is left.
    over: Rc<Semaphore>,
}

impl Terminal {
    fn ask(&self, asked: Asked) -> Result<()> {
        let sent = self.asked.send(asked);
        sent.map_err(|_| Fault::internal("The terminal has ended."))
    }
}

#[async_trait(?Send)]
impl TerminalProcess for Terminal {
    fn write(&self, data: &str) -> Result<()> {
        self.ask(Asked::Input(data.to_owned()))
    }
    fn kill(&self) {
        // One that has ended already is what was asked for.
        let _ = self.ask(Asked::End);
    }
    async fn closed(&self) -> Result<()> {
        // It never has a permit: this resolves when it is closed.
        drop(self.over.acquire().await);
        Ok(())
    }
    fn resizable(&self) -> bool {
        true
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.ask(Asked::Size(cols, rows))
    }
}

/// The text at the start of `bytes`, which keep a character that is not whole yet.
fn text(bytes: &mut Vec<u8>) -> String {
    let mut text = String::new();
    let mut rest = 0;
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        rest += chunk.valid().len() + chunk.invalid().len();
        let cut = rest == bytes.len()
            && std::str::from_utf8(chunk.invalid()).is_err_and(|error| error.error_len().is_none());
        if cut {
            rest -= chunk.invalid().len();
        } else if !chunk.invalid().is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    bytes.drain(..rest);
    text
}

/// A console that no one else uses, for as long as this exists.
struct Claim {
    guest: Rc<Guest>,
    console: usize,
}

impl Claim {
    fn new(guest: &Rc<Guest>) -> Result<Self> {
        let free = |console: &Cell<bool>| !console.replace(true);
        let Some(index) = guest.consoles.iter().position(free) else {
            fail!("Too many terminals of this machine are open.");
        };
        Ok(Self {
            guest: Rc::clone(guest),
            // The first console of a machine belongs to its own login.
            console: index + 1,
        })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.guest.consoles[self.console - 1].set(false);
    }
}

pub async fn open(guest: &Rc<Guest>, handlers: Rc<dyn TerminalHandlers>) -> Result<Terminal> {
    let claim = Claim::new(guest)?;
    let mut line = UnixStream::connect(guest.console(claim.console))
        .await
        .map_err(gone)?;
    let mut left = [0; 4096];
    while let Ok(Ok(1..)) = timeout(QUIET, line.read(&mut left)).await {}
    let shell = login(claim.console);
    let shell = guest.agent.start(SHELL, &["-c", &shell], false).await?;
    let (asked, asks) = mpsc::unbounded_channel();
    let over = Rc::new(Semaphore::new(0));
    let ends = Rc::clone(&over);
    tokio::task::spawn_local(async move {
        let code = serve(&claim, line, shell, asks, &*handlers).await;
        handlers.on_exit(code);
        drop(claim);
        ends.close();
    });
    Ok(Terminal { asked, over })
}

/// Passes on what both sides say until one of them ends, and returns the code of the shell.
async fn serve(
    claim: &Claim,
    line: UnixStream,
    shell: i64,
    mut asks: mpsc::UnboundedReceiver<Asked>,
    handlers: &dyn TerminalHandlers,
) -> Option<i32> {
    let Claim { guest, console } = claim;
    let (mut from, mut to) = line.into_split();
    let mut looks = interval(LOOK);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut bytes = Vec::new();
    let (sizes, wanted) = watch::channel((80, 24));
    // Both wait for the same agent, so neither may keep the other from going on.
    tokio::task::spawn_local(resize(Rc::clone(guest), *console, wanted));
    loop {
        tokio::select! {
            read = from.read_buf(&mut bytes) => match read {
                Ok(1..) => handlers.on_data(&text(&mut bytes)),
                _ => return None,
            },
            asked = asks.recv() => match asked {
                Some(Asked::Input(data)) => to.write_all(data.as_bytes()).await.ok()?,
                Some(Asked::Size(cols, rows)) => drop(sizes.send_replace((cols, rows))),
                Some(Asked::End) | None => {
                    let unit = unit(*console);
                    // A machine that does not answer has no terminal either.
                    let _ = guest.agent.run("/usr/bin/systemctl", &["stop", &unit], PATIENCE).await;
                    return None;
                }
            },
            _ = looks.tick() => match guest.agent.ended(shell).await {
                Ok(None) => {}
                Ok(Some(ran)) => {
                    // What the shell wrote last is on its way.
                    while let Ok(Ok(1..)) = timeout(QUIET, from.read_buf(&mut bytes)).await {
                        handlers.on_data(&text(&mut bytes));
                    }
                    return ran.code;
                }
                Err(_) => return None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_waits_until_it_is_whole() {
        let mut bytes = "あい".as_bytes()[..4].to_vec();
        assert_eq!(text(&mut bytes), "あ");
        bytes.extend(&"い".as_bytes()[1..]);
        bytes.extend(b"\xff!\xe3");
        assert_eq!(text(&mut bytes), "い\u{fffd}!");
        assert_eq!(bytes, b"\xe3");
        bytes.extend(b"!");
        assert_eq!(text(&mut bytes), "\u{fffd}!");
        assert_eq!(bytes, b"");
    }
}
