//! One participant shell. It counts against its environment until the shell inside the container
//! is confirmed gone, which the end of the local `docker exec` alone does not prove.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::pending;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use tenkacloud_core::engine::{AssertCurrent, TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::process::Child;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep_until};

use super::pty::{Pty, exit_code};

const MAX_INPUT: usize = 1024 * 1024;
const MAX_HEADER: usize = 256;
const IDENTITY: Duration = Duration::from_secs(5);

/// Announces the shell's process and start time, which together name it even after its ID is
/// reused. Fixed code: everything variable travels as a separate argument.
pub(super) const WRAPPER: &str = r#"set -f
IFS= read -r stat < /proc/$$/stat || exit 125
rest="${stat##*) }"
set -- $rest
printf '\036TENKACLOUD:%s:%s\037' "$$" "${20}"
exec /bin/sh"#;

/// Ends exactly the announced process, and succeeds only once it is gone.
pub(super) const CLEANUP: &str = r#"set -f
pid="$1"; expected="$2"
case "$pid:$expected" in *[!0-9:]*|:*|*:) exit 125;; esac
[ "$pid" -gt 1 ] || exit 125
[ -r "/proc/$pid/stat" ] || exit 0
IFS= read -r stat < "/proc/$pid/stat" || exit 125
rest="${stat##*) }"; set -- $rest
[ "${20}" = "$expected" ] || exit 0
kill -KILL "$pid" || exit 125
n=0
while [ -r "/proc/$pid/stat" ]; do
  IFS= read -r stat < "/proc/$pid/stat" || exit 0
  rest="${stat##*) }"; set -- $rest
  [ "${20}" = "$expected" ] || exit 0
  [ "$1" = Z ] && exit 0
  n=$((n+1)); [ "$n" -lt 20 ] || exit 125
  sleep 0.1
done"#;

/// The process a wrapper announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub pid: String,
    pub start_time: String,
}

impl Identity {
    fn parse(header: &str) -> Option<Self> {
        let digits = |text: &str, max: usize| {
            (1..=max).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
        };
        let (pid, start_time) = header.strip_prefix("\u{1e}TENKACLOUD:")?.split_once(':')?;
        let valid = digits(pid, 10) && digits(start_time, 20) && pid.parse::<u64>().ok()? > 1;
        valid.then(|| Self {
            pid: pid.to_owned(),
            start_time: start_time.to_owned(),
        })
    }
}

/// Confirms that the announced process is gone, ending it if necessary.
#[async_trait(?Send)]
pub(super) trait Cleanup {
    async fn confirm_gone(&self, identity: &Identity) -> Result<()>;
}

type Closed = Option<Result<()>>;

/// What the browser side has asked for and the driver has not done yet.
struct Shell {
    input: RefCell<VecDeque<u8>>,
    size: Cell<Option<(u16, u16)>>,
    identified: Cell<bool>,
    ended: Cell<bool>,
    wake: Notify,
    closed: watch::Receiver<Closed>,
    assert_current: AssertCurrent,
}

impl Shell {
    fn end(&self) {
        self.ended.set(true);
        self.wake.notify_one();
    }
}

struct Handle(Rc<Shell>);

#[async_trait(?Send)]
impl TerminalProcess for Handle {
    fn write(&self, data: &str) -> Result<()> {
        let shell = &self.0;
        if shell.ended.get() {
            return Ok(());
        }
        let revoked = || shell.identified.get() && (shell.assert_current)().is_err();
        let mut input = shell.input.borrow_mut();
        // The NUL byte is Docker's detach key here: it would leave the shell running unattended.
        if data.contains('\0') || input.len() + data.len() > MAX_INPUT || revoked() {
            shell.end();
            return Ok(());
        }
        input.extend(data.as_bytes());
        shell.wake.notify_one();
        Ok(())
    }
    fn kill(&self) {
        self.0.end();
    }
    async fn closed(&self) -> Result<()> {
        let mut closed = self.0.closed.clone();
        let result = closed.wait_for(Option::is_some).await;
        match result.map(|result| result.clone()) {
            Ok(Some(result)) => result,
            _ => Err(Fault::internal(
                "Terminal cleanup unconfirmed; admission retained.",
            )),
        }
    }
    fn resizable(&self) -> bool {
        true
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.0.size.set(Some((cols, rows)));
        self.0.wake.notify_one();
        Ok(())
    }
}

/// Text from bytes that may end inside a character.
#[derive(Default)]
struct Decoder(Vec<u8>);

impl Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = Vec::new();
        for chunk in self.0.utf8_chunks() {
            if !std::mem::take(&mut rest).is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
            text.push_str(chunk.valid());
            let invalid = chunk.invalid();
            let incomplete = std::str::from_utf8(invalid);
            if incomplete.is_err_and(|error| error.error_len().is_none()) {
                rest = invalid.to_vec();
            } else if !invalid.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        self.0 = rest;
        text
    }
}

struct Driver {
    shell: Rc<Shell>,
    pty: Pty,
    child: Child,
    handlers: Rc<dyn TerminalHandlers>,
    decoder: Decoder,
    header: String,
    identity: Option<Identity>,
}

/// What ends a session.
enum End {
    Exited(Option<i32>),
    Forced,
}

/// Runs the session until its shell is confirmed gone.
pub(super) fn start(
    pty: Pty,
    child: Child,
    cleanup: Box<dyn Cleanup>,
    handlers: Rc<dyn TerminalHandlers>,
    assert_current: AssertCurrent,
) -> Rc<dyn TerminalProcess> {
    let (closing, closed) = watch::channel(None);
    let shell = Rc::new(Shell {
        input: RefCell::default(),
        size: Cell::new(None),
        identified: Cell::new(false),
        ended: Cell::new(false),
        wake: Notify::new(),
        closed,
        assert_current,
    });
    let mut driver = Driver {
        shell: Rc::clone(&shell),
        pty,
        child,
        handlers: Rc::clone(&handlers),
        decoder: Decoder::default(),
        header: String::new(),
        identity: None,
    };
    tokio::task::spawn_local(async move {
        let end = driver.run().await;
        driver.shell.ended.set(true);
        // The process may have ended already; the container side is what decides below.
        let _ = driver.child.kill().await;
        let gone = match &driver.identity {
            Some(identity) => cleanup.confirm_gone(identity).await,
            None => Err(Fault::internal(
                "Terminal identity was not confirmed; ownership retained.",
            )),
        };
        let code = match end {
            End::Exited(code) if gone.is_ok() => code,
            _ => None,
        };
        // The browser learns of the end either way, but only a confirmed one frees the slot.
        let _ = closing.send(Some(gone));
        handlers.on_exit(code);
    });
    Rc::new(Handle(shell))
}

impl Driver {
    async fn run(&mut self) -> End {
        let deadline = Instant::now() + IDENTITY;
        let mut buffer = vec![0_u8; 16 * 1024];
        loop {
            if self.shell.ended.get() {
                return End::Forced;
            }
            if let Some(size) = self.shell.size.take()
                && self.pty.resize(size, &self.child).is_err()
            {
                return End::Forced;
            }
            let input = self.shell.input.borrow().as_slices().0.to_vec();
            let writing = self.identity.is_some() && !input.is_empty();
            let write = async {
                if writing {
                    self.pty.write(&input).await
                } else {
                    pending().await
                }
            };
            let unidentified = async {
                if self.identity.is_none() {
                    sleep_until(deadline).await;
                } else {
                    pending().await
                }
            };
            tokio::select! {
                biased;
                () = self.shell.wake.notified() => {}
                () = unidentified => return End::Forced,
                written = write => match written {
                    Ok(written) => drop(self.shell.input.borrow_mut().drain(..written)),
                    Err(_) => return End::Forced,
                },
                read = self.pty.read(&mut buffer) => match read {
                    Ok(read @ 1..) => {
                        if self.receive(&buffer[..read]).is_err() {
                            return End::Forced;
                        }
                    }
                    // The command has closed the terminal, so everything it wrote was read.
                    _ => {
                        let exited = tokio::time::timeout(IDENTITY, self.child.wait()).await;
                        return exited.map_or(End::Forced, |status| End::Exited(exit_code(status)));
                    }
                },
            }
        }
    }

    fn receive(&mut self, bytes: &[u8]) -> Result<()> {
        let text = self.decoder.decode(bytes);
        if self.identity.is_some() {
            if !text.is_empty() {
                self.handlers.on_data(&text);
            }
            return Ok(());
        }
        self.header.push_str(&text);
        let Some((header, output)) = self.header.split_once('\u{1f}') else {
            if self.header.len() > MAX_HEADER {
                fail!("The terminal did not announce its shell.");
            }
            return Ok(());
        };
        let Some(identity) = Identity::parse(header) else {
            fail!("The terminal announced an invalid shell.")
        };
        self.identity = Some(identity);
        if !output.is_empty() {
            self.handlers.on_data(output);
        }
        self.header.clear();
        self.shell.identified.set(true);
        // Input typed before now was never checked against the participant's current access.
        (self.shell.assert_current)()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_split_between_reads_arrives_whole() {
        let mut decoder = Decoder::default();
        let bytes = "aあb".as_bytes();
        assert_eq!(decoder.decode(&bytes[..2]), "a");
        assert_eq!(decoder.decode(&bytes[2..3]), "");
        assert_eq!(decoder.decode(&bytes[3..]), "あb");
        assert_eq!(decoder.decode(b"\xffx\xe3"), "\u{fffd}x");
        assert_eq!(decoder.decode(b"y"), "\u{fffd}y");
    }

    #[test]
    fn only_an_exact_announcement_names_a_shell() {
        let parsed = Identity::parse("\u{1e}TENKACLOUD:42:900").unwrap();
        assert_eq!(
            (parsed.pid.as_str(), parsed.start_time.as_str()),
            ("42", "900")
        );
        for header in [
            "TENKACLOUD:42:900",
            "x\u{1e}TENKACLOUD:42:900",
            "\u{1e}TENKACLOUD:1:900",
            "\u{1e}TENKACLOUD:42:",
            "\u{1e}TENKACLOUD:42:9;0",
            "\u{1e}TENKACLOUD:12345678901:9",
        ] {
            assert_eq!(Identity::parse(header), None, "{header:?}");
        }
    }
}
