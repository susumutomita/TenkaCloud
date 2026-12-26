//! Virtual machines for the simulated account, run by QEMU on this computer.
//!
//! Nothing in a machine is trusted: its participants are its administrators. It has a network in
//! this process that ends at a gateway, a disk of its own, and no other way out.

mod agent;
mod base;
mod disk;
mod machine;
mod make;
mod metadata;
mod network;
mod terminal;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{io_fault, private_directory};
use tenkacloud_simulator::{Condition, Machine, Machines, Progress};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, spawn_local};

use crate::base::Base;
use crate::machine::{Guest, Origin};
pub use crate::make::make_disk;

const MAX_ANSWER: usize = 1024 * 1024;
/// Commands whose end somebody can still ask for.
const MAX_COMMANDS: usize = 1000;
/// What `timeout` answers for a program that it had to end.
const TIMED_OUT: i32 = 124;

/// An error of the file or directory at `path`.
fn at(path: &Path) -> impl FnOnce(std::io::Error) -> Fault + '_ {
    |error| io_fault(path, &error)
}

/// An error that names what it is about itself.
fn gone(error: impl std::fmt::Display) -> Fault {
    Fault::internal(error.to_string())
}

/// A machine, and the task that ends with it.
type Running = (Rc<Guest>, JoinHandle<()>);
type Commands = Rc<RefCell<BTreeMap<String, Progress>>>;

/// Another way to a directory, short enough for the sockets in it: the path of one has at most 103
/// bytes on macOS.
struct Shortcut(PathBuf);

impl Shortcut {
    fn new(directory: &Path, platform: &dyn Platform) -> Result<Self> {
        let mut name = [0; 6];
        platform.random(&mut name);
        // No other user can take it away or lead it elsewhere, as for everything in this directory.
        let link = Path::new("/tmp").join(format!("tenkacloud-{}", hex(&name)));
        symlink(directory, &link).map_err(at(&link))?;
        Ok(Self(link))
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // One that stays leads nobody but its owner anywhere.
        let _ = std::fs::remove_file(&self.0);
    }
}

pub struct Guests {
    base: Rc<Base>,
    directory: Shortcut,
    platform: Rc<dyn Platform>,
    guests: RefCell<BTreeMap<String, Running>>,
    /// The machines whose files are being removed.
    leaving: Rc<RefCell<BTreeSet<String>>>,
    commands: Commands,
    starts: Rc<Semaphore>,
}

impl Guests {
    /// Machines begin with the disk at `disk`, which stays as it is, and live in `directory`.
    pub fn open(disk: &Path, directory: &Path, platform: Rc<dyn Platform>) -> Result<Self> {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        let directory = private_directory(directory)?;
        Ok(Self {
            base: Rc::new(Base::new(disk)?),
            directory: Shortcut::new(&directory, &*platform)?,
            platform,
            guests: RefCell::default(),
            leaving: Rc::default(),
            commands: Commands::default(),
            starts: Rc::new(Semaphore::new(processors)),
        })
    }

    fn guest(&self, id: &str) -> Result<Rc<Guest>> {
        match self.guests.borrow().get(id) {
            Some((guest, _)) => Ok(Rc::clone(guest)),
            None => fail!("There is no machine {id}."),
        }
    }

    /// Removes a machine that is no longer wanted, or that an earlier process left behind.
    fn remove(&self, id: String, running: Option<Running>) {
        if !self.leaving.borrow_mut().insert(id.clone()) {
            return;
        }
        let leaving = Rc::clone(&self.leaving);
        let platform = Rc::clone(&self.platform);
        let directory = self.directory.0.join(&id);
        spawn_local(async move {
            if let Some((guest, ended)) = running {
                guest.stop();
                // How it ended does not matter any more.
                let _ = ended.await;
            }
            let removed = async {
                machine::quit(&directory).await?;
                std::fs::remove_dir_all(&directory).map_err(at(&directory))
            };
            if let Err(fault) = removed.await {
                platform.log(&format!("The files of the machine {id} remain: {fault}"));
            }
            leaving.borrow_mut().remove(&id);
        });
    }

    /// Stops every machine. The next process goes on with them.
    pub async fn close(&self) {
        let guests = std::mem::take(&mut *self.guests.borrow_mut());
        join_all(guests.into_values().map(|(guest, ended)| async move {
            guest.flush().await;
            guest.stop();
            // How it ended does not matter any more.
            let _ = ended.await;
        }))
        .await;
    }
}

#[async_trait(?Send)]
impl Machines for Guests {
    fn keep(&self, machines: Vec<Machine>) {
        let mut wanted: BTreeMap<String, Machine> = machines
            .into_iter()
            .map(|one| (one.id.clone(), one))
            .collect();
        let known = machine::listed(&self.directory.0).unwrap_or_else(|fault| {
            self.platform
                .log(&format!("The machines cannot be listed: {fault}"));
            Vec::new()
        });
        let mut guests = self.guests.borrow_mut();
        let running: Vec<String> = guests.keys().cloned().collect();
        for id in running.into_iter().chain(known) {
            if !wanted.contains_key(&id) {
                let running = guests.remove(&id);
                self.remove(id, running);
            }
        }
        wanted.retain(|id, _| !guests.contains_key(id));
        for (id, machine) in wanted {
            let guest = Rc::new(Guest::new(
                machine,
                self.directory.0.join(&id),
                Origin::Base(Rc::clone(&self.base)),
                Rc::clone(&self.platform),
            ));
            let task = spawn_local(Rc::clone(&guest).live(Rc::clone(&self.starts)));
            guests.insert(id, (guest, task));
        }
    }

    fn condition(&self, id: &str) -> Condition {
        match self.guest(id) {
            Ok(guest) => guest.condition.borrow().clone(),
            Err(fault) => Condition::Ended(fault.to_string()),
        }
    }

    fn run(&self, id: &str, command: &str, script: String, seconds: u64) {
        let (guest, commands) = (self.guest(id), Rc::clone(&self.commands));
        let command = command.to_owned();
        {
            let mut commands = commands.borrow_mut();
            if commands.len() >= MAX_COMMANDS {
                commands.retain(|_, progress| *progress == Progress::Runs);
            }
            commands.insert(command.clone(), Progress::Runs);
        }
        spawn_local(async move {
            let (seconds, patience) = (seconds.to_string(), Duration::from_secs(seconds + 30));
            let arguments = ["--kill-after=5", &seconds, "/bin/sh", "-c", &script];
            let ran = async {
                guest?
                    .agent
                    .run("/usr/bin/timeout", &arguments, patience)
                    .await
            };
            let progress = match ran.await {
                Ok(Some(ran)) if ran.code != Some(TIMED_OUT) => Progress::Ended(ran),
                Ok(_) => Progress::TimedOut,
                Err(_) => Progress::Lost,
            };
            commands.borrow_mut().insert(command, progress);
        });
    }

    fn progress(&self, command: &str) -> Progress {
        let commands = self.commands.borrow();
        commands.get(command).cloned().unwrap_or(Progress::Lost)
    }

    async fn exchange(&self, id: &str, port: u16, request: &[u8], end: &[u8]) -> Result<Vec<u8>> {
        let network = self.guest(id)?.network.borrow().clone();
        let Some(network) = network else {
            fail!("The machine {id} does not run.");
        };
        let mut stream = network.connect(port).await?;
        stream.write_all(request).await.map_err(gone)?;
        let mut answer = Vec::new();
        while answer.len() < MAX_ANSWER && !answer.windows(end.len()).any(|part| part == end) {
            if stream.read_buf(&mut answer).await.map_err(gone)? == 0 {
                break;
            }
        }
        Ok(answer)
    }

    async fn terminal(
        &self,
        id: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let guest = self.guest(id)?;
        if *guest.condition.borrow() != Condition::Runs {
            fail!("The machine {id} does not run.");
        }
        Ok(Rc::new(terminal::open(&guest, handlers).await?))
    }
}
