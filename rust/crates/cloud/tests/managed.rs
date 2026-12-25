//! The host's own Simulator process and the session around it, with a shell script in its place.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::RefCell;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use support::{fault, platform, run};
use tempfile::TempDir;
use tenkacloud_cloud::{
    Exit, Installer, Launch, ManagedSimulator, Notice, Notify, Session, SimulatorToken, Stop,
};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport};
use tokio::time::sleep;

const READY: &str = r#"printf 'AWS simulation endpoint http://127.0.0.1:43210\n'"#;
const HOLD: &str = "while :; do sleep 0.05; done";
const CLEAN: Exit = Exit {
    code: Some(0),
    signal: None,
};

struct Offline;

#[async_trait(?Send)]
impl Transport for Offline {
    async fn send(&self, _: Request) -> Result<Response> {
        Err(Fault::internal("offline"))
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

struct Machine {
    data: PathBuf,
    binary: PathBuf,
    platform: Rc<dyn Platform>,
    notify: Notify,
    lines: Rc<RefCell<Vec<Notice>>>,
    _directory: TempDir,
}

impl Machine {
    fn new(script: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
        let binary = root.join("simulator.sh");
        let script = format!("#!/bin/sh\nset -eu\ntrap 'exit 0' TERM INT\n{script}\n");
        // Linux runs no file that is still open for writing, and what another test starts at this
        // moment inherits all that is open here. So another process writes it.
        let source = root.join("simulator.source");
        fs::write(&source, script).unwrap();
        let mut install = std::process::Command::new("install");
        install.args(["-m", "700"]).args([&source, &binary]);
        assert!(install.status().unwrap().success());
        let lines: Rc<RefCell<Vec<Notice>>> = Rc::default();
        let seen = Rc::clone(&lines);
        Self {
            data: root,
            binary,
            platform: platform(),
            notify: Notify::new(move |line| seen.borrow_mut().push(line)),
            lines,
            _directory: directory,
        }
    }
    fn launch(&self) -> Launch<'_> {
        Launch {
            binary: &self.binary,
            data_directory: &self.data,
            battle_bundle: None,
            startup: Some(Duration::from_secs(5)),
        }
    }
    async fn started(&self, launch: Launch<'_>) -> Result<ManagedSimulator> {
        let (_running, stop) = Stop::channel();
        ManagedSimulator::start(launch, &self.platform, &self.notify, &stop).await
    }
    async fn start(&self) -> Result<ManagedSimulator> {
        self.started(self.launch()).await
    }
    fn file(&self, name: &str) -> PathBuf {
        self.data.join("simulator").join(name)
    }
    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }
    async fn session(
        &self,
        stop: &Stop,
        battle_bundle: Option<&Path>,
        run: impl AsyncFnOnce(Stop) -> Result<()>,
    ) -> Result<()> {
        let installer = Installer::new(
            Rc::new(Offline),
            Rc::clone(&self.platform),
            self.notify.clone(),
        );
        let session = Session {
            data_directory: &self.data,
            binary: Some(&self.binary),
            battle_bundle,
            update: false,
            installer: &installer,
            platform: &self.platform,
            notify: &self.notify,
        };
        session
            .host(stop, async |settings, _, stop| {
                assert_eq!(settings.endpoint, "http://127.0.0.1:43210");
                run(stop).await
            })
            .await
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

fn bundle(machine: &Machine, name: &str) -> PathBuf {
    let directory = machine.data.join(name);
    fs::create_dir(&directory).unwrap();
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };
    let file = |path: &str, executable: bool| json!({ "path": path, "size": 1, "sha256": "b".repeat(64), "executable": executable });
    let manifest = json!({
        "os": os, "arch": arch, "archiveSha256": "a".repeat(64),
        "files": [
            file("bin/qemu-system-x86_64", true),
            file("firmware/bios-256k.bin", false),
            file("images/al2023-battle.qcow2", false),
        ],
    });
    fs::write(directory.join("manifest.json"), manifest.to_string()).unwrap();
    fs::write(directory.join("guest-bundle.tar.gz"), "archive").unwrap();
    directory
}

#[test]
fn the_simulator_gets_a_loopback_port_and_private_retained_state() {
    run(async {
        let record =
            r#"printf '%s\n' "$@" > "$START_STATE.args"; printf '%s' "$CI" > "$START_STATE.ci""#;
        let machine = Machine::new(&format!("{record}\n{READY}\n{HOLD}"));
        let simulator = machine.start().await?;
        let (state, token) = (machine.file("practice.db"), machine.file("simulator-token"));
        let settings = simulator.settings();
        assert_eq!(settings.endpoint, "http://127.0.0.1:43210");
        assert_eq!(settings.region, "ap-northeast-1");
        assert!(settings.bootstrap && settings.authority.is_none());
        assert!(matches!(&settings.token, SimulatorToken::File(path) if *path == token));
        let arguments = format!(
            "--listen=127.0.0.1:0\n--state={}\n--token-file={}\n",
            state.display(),
            token.display()
        );
        assert_eq!(machine.text("practice.db.args"), arguments);
        assert_eq!(machine.text("practice.db.ci"), "1");
        assert_eq!(
            (mode(state.parent().unwrap()), mode(&state)),
            (0o700, 0o600)
        );
        simulator.stop().await;
        simulator.stop().await;
        assert_eq!(simulator.exited().await, CLEAN);

        fs::write(&state, "retained state").unwrap();
        fs::write(&token, "retained token").unwrap();
        fs::set_permissions(&token, Permissions::from_mode(0o600)).unwrap();
        machine.start().await?.stop().await;
        assert_eq!(machine.text("practice.db"), "retained state");
        assert_eq!(machine.text("simulator-token"), "retained token");
        Ok(())
    });
}

#[test]
fn guest_files_live_exactly_as_long_as_a_battle_simulator() {
    run(async {
        for (end, kept) in [("exit 0", false), ("exit 9", true)] {
            let record = r#"printf '%s\n' "$@" > "$START_STATE.args""#;
            let machine = Machine::new(&format!("trap '{end}' TERM\n{record}\n{READY}\n{HOLD}"));
            let bundle = bundle(&machine, "bundle");
            let launch = Launch {
                battle_bundle: Some(&bundle),
                ..machine.launch()
            };
            let simulator = machine.started(launch).await?;
            let config = machine.file("battle-runtime.json");
            let expected = format!("--battle-runtime-config={}", config.display());
            assert_eq!(
                machine.text("practice.db.args").lines().last(),
                Some(expected.as_str())
            );
            let content: Value = serde_json::from_str(&machine.text("battle-runtime.json"))?;
            let guests = PathBuf::from(content["runtimeDirectory"].as_str().unwrap());
            assert!(guests.is_dir());
            simulator.stop().await;
            assert_eq!(guests.exists(), kept);
            assert_eq!(machine.lines.borrow().len(), usize::from(kept));
            if kept {
                fs::remove_dir(guests).unwrap();
            }
        }
        Ok(())
    });
}

#[test]
fn a_simulator_that_does_not_become_ready_is_stopped_without_its_output() {
    run(async {
        let machine = Machine::new("echo synthetic-secret; echo synthetic-secret >&2; exit 19");
        let refusal = fault(machine.start().await);
        assert!(
            refusal.starts_with("Managed Simulator could not start."),
            "{refusal}"
        );
        assert!(!refusal.contains("secret"));
        let missing = machine.data.join("missing");
        let refused = machine
            .started(Launch {
                binary: &missing,
                ..machine.launch()
            })
            .await;
        assert!(fault(refused).contains("missing or not executable"));

        let lines = [
            "AWS simulation endpoint http://example.com:4566".to_owned(),
            "AWS simulation endpoint http://127.0.0.1:0".to_owned(),
            "AWS simulation endpoint http://127.0.0.1:+80".to_owned(),
            "AWS simulation endpoint http://127.0.0.1:65536".to_owned(),
            "AWS simulation endpoint http://user:secret@127.0.0.1:4566".to_owned(),
            " AWS simulation endpoint http://127.0.0.1:4566".to_owned(),
            format!(
                "{}AWS simulation endpoint http://127.0.0.1:43210",
                "x".repeat(512)
            ),
        ];
        let echo = lines.map(|line| format!("echo '{line}'")).join("\n");
        let machine = Machine::new(&format!("echo $$ > \"$START_STATE.pid\"\n{echo}\n{HOLD}"));
        let launch = Launch {
            startup: Some(Duration::from_millis(300)),
            ..machine.launch()
        };
        assert!(fault(machine.started(launch).await).contains("timed out"));
        assert!(!running(&machine.text("practice.db.pid")));
        Ok(())
    });
}

fn running(pid: &str) -> bool {
    let kill = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .output();
    kill.unwrap().status.success()
}

#[test]
fn a_stop_request_ends_the_startup() {
    run(async {
        let machine = Machine::new(&format!("echo $$ > \"$START_STATE.pid\"\n{HOLD}"));
        let (stopping, stop) = Stop::channel();
        let start =
            || ManagedSimulator::start(machine.launch(), &machine.platform, &machine.notify, &stop);
        let (refused, ()) = futures_util::future::join(start(), async {
            sleep(Duration::from_millis(100)).await;
            stopping.stop();
        })
        .await;
        assert!(fault(refused).contains("cancelled"));
        assert!(!running(&machine.text("practice.db.pid")));
        fs::remove_dir_all(machine.data.join("simulator")).unwrap();
        assert!(fault(start().await).contains("cancelled"));
        assert!(!machine.data.join("simulator").exists());
        Ok(())
    });
}

#[test]
fn stopping_ends_the_whole_group_and_nothing_else() {
    run(async {
        let mut unrelated = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let machine = Machine::new(&format!("trap '' TERM\n{READY}\n{HOLD}"));
        let simulator = machine.start().await.unwrap();
        let before = Instant::now();
        simulator.stop().await;
        assert!(before.elapsed() < Duration::from_millis(1800));
        assert_eq!(
            simulator.exited().await,
            Exit {
                code: None,
                signal: Some(9)
            }
        );
        assert!(unrelated.try_wait().unwrap().is_none());
        unrelated.kill().unwrap();
        unrelated.wait().unwrap();

        // A descendant outlives the direct child and is still stopped.
        let child =
            format!("(trap 'printf stopped > \"$START_STATE.stopped\"; exit 0' TERM; {HOLD}) &");
        let machine = Machine::new(&format!("{child}\nsleep 0.1\n{READY}\nsleep 0.05\nexit 17"));
        let simulator = machine.start().await?;
        assert_eq!(
            simulator.exited().await,
            Exit {
                code: Some(17),
                signal: None
            }
        );
        simulator.stop().await;
        assert_eq!(machine.text("practice.db.stopped"), "stopped");
        Ok(())
    });
}

#[test]
fn a_shared_or_linked_data_directory_is_refused_unchanged() {
    run(async {
        let machine = Machine::new(&format!("{READY}\n{HOLD}"));
        let state = machine.data.join("simulator");
        fs::create_dir(&state).unwrap();
        fs::set_permissions(&state, Permissions::from_mode(0o755)).unwrap();
        assert!(fault(machine.start().await).contains("owner-only"));
        assert_eq!(mode(&state), 0o755);
        fs::set_permissions(&state, Permissions::from_mode(0o700)).unwrap();
        let retained = machine.data.join("retained");
        fs::write(&retained, "retained data").unwrap();
        for name in ["practice.db", "simulator-token"] {
            symlink(&retained, state.join(name)).unwrap();
            assert!(fault(machine.start().await).contains("without links"));
            fs::remove_file(state.join(name)).unwrap();
        }
        assert_eq!(fs::read_to_string(&retained).unwrap(), "retained data");

        let (real, alias) = (machine.data.join("real"), machine.data.join("alias"));
        fs::create_dir(&real).unwrap();
        symlink(&real, &alias).unwrap();
        let refused = machine
            .started(Launch {
                data_directory: &alias,
                ..machine.launch()
            })
            .await;
        assert!(fault(refused).contains("without symlinks"));
        assert!(!real.join("simulator").exists());
        Ok(())
    });
}

#[test]
fn a_session_drains_the_host_before_its_simulator_stops() {
    run(async {
        let machine = Machine::new(&format!("echo $$ > \"$START_STATE.pid\"\n{READY}\n{HOLD}"));
        let alive = || running(&machine.text("practice.db.pid"));
        let (stopping, stop) = Stop::channel();
        let hosted = machine.session(&stop, None, async |stop| {
            assert!(!stop.requested());
            stopping.stop();
            stop.wait().await;
            sleep(Duration::from_millis(50)).await;
            assert!(alive());
            Ok(())
        });
        hosted.await?;
        assert!(!alive());
        let (_running, stop) = Stop::channel();
        let failed = machine.session(&stop, None, async |_| Err(Fault::internal("host failed")));
        assert_eq!(fault(failed.await), "host failed");
        assert!(!alive());
        Ok(())
    });
}

#[test]
fn an_unexpected_exit_stops_the_host_and_is_reported() {
    run(async {
        let machine = Machine::new(&format!("{READY}\nsleep 0.05\nexit 17"));
        let (_running, stop) = Stop::channel();
        let drained = RefCell::new(false);
        let hosted = machine.session(&stop, None, async |stop| {
            stop.wait().await;
            *drained.borrow_mut() = true;
            Ok(())
        });
        assert!(fault(hosted.await).contains("exited unexpectedly"));
        assert!(drained.take());
        Ok(())
    });
}

#[test]
fn a_battle_bundle_is_explicit_or_in_its_default_place() {
    run(async {
        let machine = Machine::new(&format!("{READY}\n{HOLD}"));
        let (_running, stop) = Stop::channel();
        let said = || machine.lines.take();
        let missing = machine.data.join("nope");
        let refused = machine
            .session(&stop, Some(&missing), async |_| Ok(()))
            .await;
        assert_eq!(
            fault(refused),
            format!("Battle bundle not found: {}", missing.display())
        );
        assert!(!machine.data.join("simulator").exists());

        machine.session(&stop, None, async |_| Ok(())).await?;
        let default = machine.data.join("battle-bundle");
        let lines = said();
        let [Notice::Info(line)] = &lines[..] else {
            panic!("one line: {lines:?}")
        };
        assert!(line.starts_with("Battle VM runtime: off."));
        assert!(line.contains(default.to_str().unwrap()) && line.contains("build_bundle.py"));

        let explicit = bundle(&machine, "explicit");
        bundle(&machine, "battle-bundle");
        for (given, used) in [(None, &default), (Some(explicit.as_path()), &explicit)] {
            machine.session(&stop, given, async |_| Ok(())).await?;
            let expected = Notice::Info(format!("Battle VM runtime: {}", used.display()));
            assert_eq!(said(), [expected]);
        }
        Ok(())
    });
}
