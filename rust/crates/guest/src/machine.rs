//! One virtual machine: its files, its QEMU, and the way into it.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{create_new, private_directory};
use tenkacloud_https::message::Transport;
use tenkacloud_simulator::{Condition, Machine};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{Semaphore, watch};
use tokio::time::{sleep, timeout};

use crate::agent::Agent;
use crate::base::Base;
use crate::metadata::Metadata;
use crate::network::{Address, MACHINE_MAC, Network};
use crate::terminal::CONSOLES;
use crate::{at, disk, gone};

const MONITOR: &str = "monitor";
const AGENT: &str = "agent";
const NETWORK: &str = "network";
const LOG: &str = "qemu.log";
/// The digest of the disk that the machine began with.
const BASE: &str = "base";
pub const DISK: &str = "disk.qcow2";
/// A directory that QEMU shows to the machine as a disk, from which cloud-init reads.
const SEED: &str = "seed";

/// For QEMU to open its sockets.
const LAUNCH: Duration = Duration::from_secs(30);
/// For the machine to start, on a computer that has to imitate its processor.
const BOOT: Duration = Duration::from_secs(15 * 60);
/// For what the machine does at its first start.
const SETUP: Duration = Duration::from_secs(15 * 60);
/// For the machine to write to its disk what it has in its memory.
const FLUSH: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(50);

/// What a machine begins with.
pub enum Origin {
    /// The disk of all machines, which it leaves as it is.
    Base(Rc<Base>),
    /// A disk of its own, which is in its directory already and becomes that one.
    Image {
        qemu: PathBuf,
        packages: Rc<dyn Transport>,
    },
}

pub struct Guest {
    pub machine: Machine,
    directory: PathBuf,
    origin: Origin,
    platform: Rc<dyn Platform>,
    pub condition: RefCell<Condition>,
    pub agent: Agent,
    pub network: RefCell<Option<Network>>,
    /// Which consoles are in use, from the second one on.
    pub consoles: [Cell<bool>; CONSOLES],
    /// Whether the machine shall stop.
    stopped: watch::Sender<bool>,
}

/// Ends the QEMU that an earlier process left behind, which may still write to the disk.
pub async fn quit(directory: &Path) -> Result<()> {
    let mut monitor = match UnixStream::connect(directory.join(MONITOR)).await {
        Ok(monitor) => monitor,
        Err(error)
            if [ErrorKind::NotFound, ErrorKind::ConnectionRefused].contains(&error.kind()) =>
        {
            return Ok(());
        }
        Err(error) => return Err(gone(error)),
    };
    monitor.write_all(b"quit\n").await.map_err(gone)?;
    let mut told = Vec::new();
    match timeout(LAUNCH, monitor.read_to_end(&mut told)).await {
        // It may end before it has answered.
        Ok(_) => Ok(()),
        Err(_) => fail!("An earlier QEMU of this machine does not end."),
    }
}

impl Guest {
    pub fn new(
        machine: Machine,
        directory: PathBuf,
        origin: Origin,
        platform: Rc<dyn Platform>,
    ) -> Self {
        Self {
            agent: Agent::new(directory.join(AGENT)),
            machine,
            directory,
            origin,
            platform,
            condition: RefCell::new(Condition::Starts),
            network: RefCell::new(None),
            consoles: Default::default(),
            stopped: watch::Sender::new(false),
        }
    }

    pub fn console(&self, console: usize) -> PathBuf {
        self.directory.join(format!("console{console}"))
    }

    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    /// Runs until the machine ends or is stopped. Its QEMU never outlives this.
    pub async fn live(self: Rc<Self>, starts: Rc<Semaphore>) {
        let mut stopped = self.stopped.subscribe();
        let ended = tokio::select! {
            ended = self.run(&starts) => match ended {
                Ok(()) => "The machine was shut down.".to_owned(),
                Err(fault) => fault.to_string(),
            },
            _ = stopped.wait_for(|stopped| *stopped) => "The machine was stopped.".to_owned(),
        };
        *self.network.borrow_mut() = None;
        *self.condition.borrow_mut() = Condition::Ended(ended);
    }

    pub async fn run(&self, starts: &Semaphore) -> Result<()> {
        // Machines that start together take the processor from each other.
        let turn = starts.acquire().await.map_err(gone)?;
        self.prepare().await?;
        let mut qemu = self.launch()?;
        let boots = async {
            self.boot().await?;
            *self.condition.borrow_mut() = Condition::Runs;
            drop(turn);
            std::future::pending::<Result<()>>().await
        };
        tokio::select! {
            failed = boots => failed,
            ended = qemu.wait() => {
                if ended.map_err(gone)?.success() {
                    return Ok(());
                }
                let log = self.directory.join(LOG);
                let log = fs::read_to_string(&log).map_err(at(&log))?;
                let last = log.trim_end().lines().next_back().unwrap_or_default();
                fail!("QEMU failed: {last}");
            }
        }
    }

    /// Everything that a machine keeps. One that has it goes on from there.
    async fn prepare(&self) -> Result<()> {
        let Origin::Base(base) = &self.origin else {
            return self.seed();
        };
        quit(&self.directory).await?;
        let (kept, digest) = (self.directory.join(BASE), base.digest().await?);
        match fs::read_to_string(&kept) {
            Ok(began) if began == digest => return Ok(()),
            Ok(_) => fail!("The machine began with another machine disk. Deploy it again."),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(at(&kept)(error)),
            Err(_) => {}
        }
        // Whatever is there comes from an attempt that was cut off.
        if self.directory.exists() {
            fs::remove_dir_all(&self.directory).map_err(at(&self.directory))?;
        }
        private_directory(&self.directory)?;
        self.seed()?;
        disk::create(&base.disk, &self.directory.join(DISK))?;
        // Last, as it says that the rest is there.
        fs::write(&kept, digest).map_err(at(&kept))
    }

    /// Writes what cloud-init reads.
    fn seed(&self) -> Result<()> {
        let seed = private_directory(&self.directory.join(SEED))?;
        let Machine { id, host_name, .. } = &self.machine;
        let identity = json!({ "instance-id": id, "local-hostname": host_name });
        let address = Address::of(&self.machine);
        let network = json!({
            "version": 1,
            "config": [{
                "type": "physical",
                "name": "eth0",
                "mac_address": MACHINE_MAC,
                "subnets": [{
                    "type": "static",
                    "address": format!("{}/{}", address.ip, address.prefix),
                    "gateway": address.gateway(),
                }],
            }],
        });
        // JSON is YAML too.
        let write = |path: &Path, text: &[u8]| fs::write(path, text).map_err(at(path));
        write(&seed.join("meta-data"), identity.to_string().as_bytes())?;
        write(&seed.join("network-config"), network.to_string().as_bytes())?;
        write(&seed.join("user-data"), &self.machine.user_data)
    }

    fn launch(&self) -> Result<Child> {
        let file = |path: &Path| json!({ "driver": "file", "filename": path });
        let (qemu, backing) = match &self.origin {
            Origin::Base(base) => (
                &base.qemu,
                json!({ "driver": "qcow2", "read-only": true, "file": file(&base.disk) }),
            ),
            Origin::Image { qemu, .. } => (qemu, Value::Null),
        };
        let disk = json!({
            "driver": "qcow2",
            "node-name": "disk",
            "file": file(Path::new(DISK)),
            "backing": backing,
        });
        let seed = json!({
            "driver": "vvfat",
            "node-name": "seed",
            "read-only": true,
            "dir": SEED,
            "label": "cidata",
        });
        let mut arguments: Vec<String> = [
            // What QEMU has translated would otherwise take another gigabyte in the end.
            "-no-user-config -nodefaults -machine pc -accel tcg,tb-size=256",
            "-cpu max -smp 1 -display none",
            "-vga none -serial none -device virtio-serial-pci",
        ]
        .iter()
        .flat_map(|arguments| arguments.split(' '))
        .map(str::to_owned)
        .collect();
        let mut add = |name: &str, value: String| arguments.extend([name.to_owned(), value]);
        let socket = |name: &str| format!("unix:{name},server=on,wait=off");
        if cfg!(target_os = "linux") {
            let denied = "obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny";
            add("-sandbox", format!("on,{denied}"));
        }
        add("-name", self.machine.id.clone());
        add("-m", self.machine.memory_mib.to_string());
        add("-monitor", socket(MONITOR));
        for (blockdev, node) in [(disk, "disk"), (seed, "seed")] {
            add("-blockdev", blockdev.to_string());
            add("-device", format!("virtio-blk-pci,drive={node}"));
        }
        let mut port = |id: &str, backend: &str, device: &str| {
            add("-chardev", format!("{backend},id={id}"));
            add("-device", format!("{device},chardev={id}"));
        };
        let line = |name: &str| format!("socket,path={name},server=on,wait=off");
        let agent = "virtserialport,name=org.qemu.guest_agent.0";
        port("agent", &line(AGENT), agent);
        port("console0", "null", "virtconsole");
        for console in 1..=CONSOLES {
            let name = format!("console{console}");
            port(&name, &line(&name), "virtconsole");
        }
        let stream = format!("server=on,addr.type=unix,addr.path={NETWORK}");
        add("-netdev", format!("stream,id=network,{stream}"));
        let card = format!("virtio-net-pci,netdev=network,mac={MACHINE_MAC},romfile=");
        add("-device", card);

        for name in listed(&self.directory)? {
            let left = [MONITOR, AGENT, NETWORK, LOG].contains(&&*name);
            if left || name.starts_with("console") {
                let path = self.directory.join(name);
                fs::remove_file(&path).map_err(at(&path))?;
            }
        }
        let log = self.directory.join(LOG);
        let log = create_new(&log).map_err(at(&log))?;
        let mut command = Command::new(qemu);
        command
            .args(arguments)
            .current_dir(&self.directory)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            // Ctrl+C in the terminal of the host is for the host.
            .process_group(0)
            .kill_on_drop(true);
        command.spawn().map_err(at(qemu))
    }

    /// Waits for the machine to take commands, and for its first start to be over.
    async fn boot(&self) -> Result<()> {
        let path = self.directory.join(NETWORK);
        let link = async {
            loop {
                match UnixStream::connect(&path).await {
                    Ok(link) => return link,
                    Err(_) => sleep(RETRY).await,
                }
            }
        };
        let Ok(link) = timeout(LAUNCH, link).await else {
            fail!("QEMU does not open its sockets.");
        };
        let mut random = [0; 24];
        self.platform.random(&mut random);
        let (seed, token) = random.split_at(8);
        let metadata = Metadata {
            values: self.machine.metadata.clone(),
            user_data: self.machine.user_data.clone(),
            token: hex(token),
            packages: match &self.origin {
                Origin::Base(_) => None,
                Origin::Image { packages, .. } => Some(Rc::clone(packages)),
            },
        };
        let seed = u64::from_le_bytes(seed.try_into().expect("eight bytes"));
        let address = Address::of(&self.machine);
        let network = Network::new(link, address, Rc::new(metadata), seed);
        *self.network.borrow_mut() = Some(network);
        if self.agent.wait(BOOT).await.is_err() {
            fail!("The machine did not start in time.");
        }
        // Whatever comes of it, the machine runs, as one of AWS does.
        let _: Result<_> = self
            .agent
            .run("/usr/bin/cloud-init", &["status", "--wait"], SETUP)
            .await;
        Ok(())
    }

    /// Lets the machine write what it only remembers.
    pub async fn flush(&self) {
        if *self.condition.borrow() == Condition::Runs {
            let sync = self.agent.run("/usr/bin/sync", &[], FLUSH);
            // One that does not answer loses it, as in a power failure.
            let _ = timeout(FLUSH, sync).await;
        }
    }
}

impl Address {
    pub fn of(machine: &Machine) -> Self {
        Self {
            ip: machine.ip,
            prefix: machine.prefix,
        }
    }
}

/// What a directory of machines contains, by name.
pub fn listed(directory: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(at(directory))? {
        names.push(
            entry
                .map_err(at(directory))?
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(names)
}
