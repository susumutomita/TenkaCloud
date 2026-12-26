//! Terminals of a machine: a login shell at one of its serial consoles.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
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
/// When nothing arrives for so long, a shell has written its last.
const QUIET: Duration = Duration::from_millis(100);
/// Then it does not matter what arrives: whoever is in the machine can write to a console forever.
const LAST: Duration = Duration::from_secs(1);
/// What is typed, or pasted, before a program of the machine reads it.
const MAX_INPUT: usize = 1024 * 1024;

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

/// Hears what a shell wrote last.
async fn rest(line: &mut (impl AsyncRead + Unpin), mut heard: impl FnMut(&[u8])) {
    let mut bytes = [0; 4096];
    let hears = async {
        while let Ok(Ok(length @ 1..)) = timeout(QUIET, line.read(&mut bytes)).await {
            heard(&bytes[..length]);
        }
    };
    let _ = timeout(LAST, hears).await;
}

pub async fn open(guest: &Rc<Guest>, handlers: Rc<dyn TerminalHandlers>) -> Result<Terminal> {
    let claim = Claim::new(guest)?;
    let mut line = UnixStream::connect(guest.console(claim.console))
        .await
        .map_err(gone)?;
    rest(&mut line, |_| ()).await;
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
    let mut input = Vec::new();
    let (sizes, wanted) = watch::channel((80, 24));
    // Both wait for the same agent, so neither may keep the other from going on.
    tokio::task::spawn_local(resize(Rc::clone(guest), *console, wanted));
    loop {
        tokio::select! {
            read = from.read_buf(&mut bytes) => match read {
                Ok(1..) => handlers.on_data(&text(&mut bytes)),
                _ => return None,
            },
            written = to.write(&input), if !input.is_empty() => match written {
                Ok(length @ 1..) => drop(input.drain(..length)),
                _ => return None,
            },
            asked = asks.recv() => match asked {
                Some(Asked::Input(data)) if input.len() + data.len() <= MAX_INPUT => {
                    input.extend(data.as_bytes());
                }
                Some(Asked::Size(cols, rows)) => drop(sizes.send_replace((cols, rows))),
                // Somebody closed it, or nothing in the machine reads what is typed.
                Some(Asked::Input(_) | Asked::End) | None => break,
            },
            _ = looks.tick() => match guest.agent.ended(shell).await {
                Ok(None) => {}
                Ok(Some(ran)) => {
                    rest(&mut from, |last| {
                        bytes.extend(last);
                        handlers.on_data(&text(&mut bytes));
                    })
                    .await;
                    return ran.code;
                }
                Err(_) => return None,
            },
        }
    }
    let unit = unit(*console);
    let stop = ["stop", &unit];
    let stops = guest.agent.run("/usr/bin/systemctl", &stop, PATIENCE);
    // A machine that does not answer has no terminal either.
    let _ = timeout(PATIENCE, stops).await;
    None
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    use futures_util::future::LocalBoxFuture;
    use serde_json::{Value, json};
    use tenkacloud_core::platform::Platform;
    use tenkacloud_https::message::{Request, Response, Transport};
    use tenkacloud_simulator::Machine;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::task::{LocalSet, spawn_local};
    use tokio::time::sleep;

    use super::*;
    use crate::machine::Origin;

    /// Neither is needed for a terminal.
    struct Nothing;

    #[async_trait(?Send)]
    impl Transport for Nothing {
        async fn send(&self, _: Request) -> Result<Response> {
            unreachable!()
        }
        fn elapsed(&self, _: u64) -> LocalBoxFuture<'static, ()> {
            unreachable!()
        }
    }

    impl Platform for Nothing {
        fn now(&self) -> i64 {
            unreachable!()
        }
        fn random(&self, _: &mut [u8]) {
            unreachable!()
        }
        fn log(&self, _: &str) {
            unreachable!()
        }
        fn sleep(&self, _: u64) -> LocalBoxFuture<'static, ()> {
            unreachable!()
        }
        fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
            unreachable!()
        }
        fn spawn(&self, _: LocalBoxFuture<'static, ()>) {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct Screen {
        shown: RefCell<String>,
        ended: Cell<Option<Option<i32>>>,
    }

    impl TerminalHandlers for Screen {
        fn on_data(&self, chunk: &str) {
            self.shown.borrow_mut().push_str(chunk);
        }
        fn on_exit(&self, code: Option<i32>) {
            self.ended.set(Some(code));
        }
    }

    /// The agent of a machine whose shell ends with 7 when `shell` says so. Everything else that it
    /// is told to run ends at once.
    async fn agent(at: PathBuf, shell: Rc<Cell<bool>>) {
        let listener = UnixListener::bind(at).unwrap();
        let mut started = 0;
        loop {
            let (line, _) = listener.accept().await.unwrap();
            let mut line = BufReader::new(line);
            let mut asked = String::new();
            while line.read_line(&mut asked).await.unwrap() > 0 {
                let question: Value = serde_json::from_str(&asked).unwrap();
                let arguments = &question["arguments"];
                let answer = match question["execute"].as_str().unwrap() {
                    "guest-sync" => arguments["id"].clone(),
                    "guest-exec" => {
                        started += 1;
                        json!({ "pid": started })
                    }
                    _ if arguments["pid"] == 1 => json!({ "exited": shell.get(), "exitcode": 7 }),
                    _ => json!({ "exited": true, "exitcode": 0 }),
                };
                let answer = format!("{}\n", json!({ "return": answer }));
                line.write_all(answer.as_bytes()).await.unwrap();
                asked.clear();
            }
        }
    }

    /// A machine without QEMU, whose first console says `noise` all the time and reads nothing.
    fn guest(directory: &Path, noise: &'static str, shell: &Rc<Cell<bool>>) -> Rc<Guest> {
        let machine = Machine {
            id: "i-0".to_owned(),
            memory_mib: 1024,
            ip: [10, 99, 1, 4].into(),
            prefix: 24,
            host_name: String::new(),
            user_data: Vec::new(),
            metadata: Default::default(),
        };
        let origin = Origin::Image {
            qemu: PathBuf::new(),
            packages: Rc::new(Nothing),
        };
        let guest = Guest::new(machine, directory.to_owned(), origin, Rc::new(Nothing));
        spawn_local(agent(directory.join("agent"), Rc::clone(shell)));
        let console = UnixListener::bind(guest.console(1)).unwrap();
        spawn_local(async move {
            let (mut line, _) = console.accept().await.unwrap();
            while line.write_all(noise.as_bytes()).await.is_ok() {
                sleep(QUIET / 5).await;
            }
        });
        Rc::new(guest)
    }

    async fn soon<T>(what: &str, done: impl Future<Output = T>) -> T {
        let done = timeout(Duration::from_secs(10), done).await;
        done.unwrap_or_else(|_| panic!("{what} takes too long"))
    }

    fn run(test: impl Future<Output = ()>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        LocalSet::new().block_on(&runtime.unwrap(), test);
    }

    #[test]
    fn a_console_that_is_never_silent_opens_and_closes() {
        run(async {
            for ends in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let (shell, screen) = (Rc::default(), Rc::new(Screen::default()));
                let guest = guest(directory.path(), "noise ", &shell);
                let opens = open(&guest, Rc::clone(&screen) as _);
                let terminal = soon("opening", opens).await.unwrap();
                if ends {
                    shell.set(true);
                } else {
                    terminal.kill();
                }
                soon("closing", terminal.closed()).await.unwrap();
                assert_eq!(screen.ended.get(), Some(ends.then_some(7)));
                assert!(!ends || screen.shown.borrow().contains("noise"));
                assert!(!guest.consoles[0].get());
            }
        });
    }

    #[test]
    fn input_that_nobody_reads_keeps_no_terminal_open() {
        run(async {
            for pastes in [1, 3] {
                let directory = tempfile::tempdir().unwrap();
                let screen = Rc::new(Screen::default());
                let guest = guest(directory.path(), "", &Rc::default());
                let opens = open(&guest, Rc::clone(&screen) as _);
                let terminal = soon("opening", opens).await.unwrap();
                for _ in 0..pastes {
                    terminal.write(&"x".repeat(MAX_INPUT)).unwrap();
                }
                if pastes == 1 {
                    // It is taken, and the terminal goes on.
                    sleep(LOOK).await;
                    assert_eq!(screen.ended.get(), None);
                    terminal.kill();
                }
                soon("closing", terminal.closed()).await.unwrap();
                assert_eq!(screen.ended.get(), Some(None));
            }
        });
    }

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
