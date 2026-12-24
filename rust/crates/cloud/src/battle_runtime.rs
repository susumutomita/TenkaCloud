//! Same-machine Battle VM runtime for the managed Simulator.
//!
//! The bundle is built on this machine by TenkaCloudSimulator's `test/battle/image/build_bundle.py`
//! (pinned QEMU, firmware and prepared Amazon Linux disk). The host writes the Simulator's private
//! runtime configuration next to its state and gives the guests a short private directory: guest
//! control sockets live below it and Unix socket paths are limited to 103 bytes on macOS.
//!
//! The clock domain is this machine's wall clock, which both this host (probe deadlines) and the
//! Simulator (protocol 1) read. A wall-clock step can make one probe miss its deadline; that probe
//! is reported as an error and retried, never scored.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{create_new, io_fault, lstat, open_read, resolve};

use crate::notice::Notify;
use crate::validate;

const EMULATOR: &str = "bin/qemu-system-x86_64";
const FIRMWARE: &str = "firmware/bios-256k.bin";
const BASE_DISK: &str = "images/al2023-battle.qcow2";
/// Template AMI aliases resolve to this local image (an alias, not a download request).
const IMAGE_ID: &str = "ami-0a1b2c3d4e5f60718";
const CLOCK_DOMAIN: &str = "tenkacloud-host-wallclock-1";
/// The Simulator bounds a runtime to 24 hours from its startup.
const LIFETIME_MS: i64 = 23 * 60 * 60_000;
/// Room for `/guest-<10 digits>/session.sock` below the runtime directory on macOS.
const MAX_RUNTIME_DIRECTORY: usize = 70;
const MAX_MANIFEST: u64 = 1024 * 1024;

pub(crate) struct BattleRuntime {
    pub config: PathBuf,
    directory: PathBuf,
}

#[derive(Deserialize)]
struct BundleFile {
    path: String,
    #[serde(rename = "size")]
    _size: u64,
    sha256: String,
    #[serde(default)]
    executable: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    os: String,
    arch: String,
    archive_sha256: String,
    files: Vec<BundleFile>,
}

pub(crate) fn not_found(bundle: &Path) -> Fault {
    Fault::internal(format!("Battle bundle not found: {}", bundle.display()))
}

fn unusable(bundle: &Path) -> Fault {
    Fault::internal(format!(
        "The Battle bundle at {} must be a directory holding manifest.json and guest-bundle.tar.gz from TenkaCloudSimulator test/battle/image/build_bundle.py, built on this machine.",
        bundle.display()
    ))
}

fn machine() -> Result<(&'static str, &'static str)> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        _ => "",
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => "",
    };
    if os.is_empty() || arch.is_empty() {
        fail!(
            "The Battle VM runtime runs on Linux or macOS (amd64 or arm64); on Windows use WSL2."
        );
    }
    Ok((os, arch))
}

/// The manifest's text and the digest of its session disk.
fn read_manifest(bundle: &Path) -> Result<(Vec<u8>, String)> {
    let mut raw = Vec::new();
    let read = open_read(&bundle.join("manifest.json"))
        .and_then(|file| file.take(MAX_MANIFEST + 1).read_to_end(&mut raw));
    if read.is_err() || raw.len() as u64 > MAX_MANIFEST {
        return Err(unusable(bundle));
    }
    let manifest: Option<Manifest> = serde_json::from_slice(&raw).ok();
    let manifest = manifest.filter(|manifest| {
        manifest.files.len() >= 3
            && validate::sha256(&manifest.archive_sha256)
            && manifest
                .files
                .iter()
                .all(|file| validate::sha256(&file.sha256))
    });
    let manifest = manifest.ok_or_else(|| unusable(bundle))?;
    let (os, arch) = machine()?;
    if (manifest.os.as_str(), manifest.arch.as_str()) != (os, arch) {
        fail!(
            "This Battle bundle was built for {}/{}, not this {os}/{arch} machine. Build it here with build_bundle.py.",
            manifest.os,
            manifest.arch
        );
    }
    let file = |path: &str| manifest.files.iter().find(|file| file.path == path);
    let disk = file(BASE_DISK).filter(|disk| !disk.executable);
    match (file(EMULATOR), file(FIRMWARE), disk) {
        (Some(emulator), Some(_), Some(disk)) if emulator.executable => {
            Ok((raw, disk.sha256.clone()))
        }
        _ => Err(unusable(bundle)),
    }
}

impl BattleRuntime {
    /// Validates the bundle, then writes a fresh private runtime configuration and directory.
    pub fn prepare(bundle: &Path, state: &Path, platform: &dyn Platform) -> Result<Self> {
        let bundle = resolve(bundle)?;
        if lstat(&bundle)?.is_none() {
            return Err(not_found(&bundle));
        }
        let manifest = bundle.join("manifest.json");
        let archive = bundle.join("guest-bundle.tar.gz");
        for path in [&manifest, &archive] {
            if !lstat(path)
                .ok()
                .flatten()
                .is_some_and(|stat| stat.is_file())
            {
                return Err(unusable(&bundle));
            }
        }
        let (raw, session_image) = read_manifest(&bundle)?;
        let config = state.join("battle-runtime.json");
        // Replace only a previous private regular file; never follow or overwrite a link.
        let previous = lstat(&config)?;
        if previous.as_ref().is_some_and(|stat| !stat.is_file()) {
            fail!("The Battle runtime configuration path is not a regular file.");
        }
        let runtime = Self {
            config,
            directory: runtime_directory(platform)?,
        };
        let started = platform.now();
        let until = started + LIFETIME_MS;
        let content = json!({
            "bundleManifest": manifest,
            "bundleArchive": archive,
            "manifestSha256": sha256_hex(&raw),
            "sessionImageSha256": session_image,
            "runtimeDirectory": runtime.directory,
            "layout": { "emulator": EMULATOR, "firmware": FIRMWARE, "baseDisk": BASE_DISK },
            "imageIds": [IMAGE_ID],
            "lifetimeUntilMs": until,
            "clock": {
                "domain": CLOCK_DOMAIN,
                "validFromMs": started - 1000,
                "validUntilMs": until,
            },
        });
        let content = format!("{}\n", serde_json::to_string_pretty(&content)?);
        let written = previous
            .map_or(Ok(()), |_| fs::remove_file(&runtime.config))
            .and_then(|()| create_new(&runtime.config)?.write_all(content.as_bytes()));
        if let Err(error) = written {
            // No guest has used the directory yet.
            let _ = fs::remove_dir(&runtime.directory);
            return Err(io_fault(&runtime.config, &error));
        }
        Ok(runtime)
    }

    /// The Simulator keeps each guest's disk copy until it exits. The directory goes only after a
    /// clean exit; otherwise the Simulator could not confirm cleanup and the files are evidence.
    pub fn release(&self, clean: bool, notify: &Notify) {
        if clean && fs::remove_dir_all(&self.directory).is_ok() {
            return;
        }
        let reason = if clean {
            "they could not be removed"
        } else {
            "the Simulator did not exit cleanly"
        };
        notify.warn(format!(
            "Simulator Battle runtime files were kept at {} because {reason}. Remove them after checking that no qemu-system-x86_64 process remains.",
            self.directory.display()
        ));
    }
}

/// A short, private directory that is no link (macOS `/tmp` is a link to `/private/tmp`).
fn runtime_directory(platform: &dyn Platform) -> Result<PathBuf> {
    let root = Path::new("/tmp");
    let root = root
        .canonicalize()
        .map_err(|error| io_fault(root, &error))?;
    let mut name = [0; 6];
    platform.random(&mut name);
    let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = root.join(format!("tcb-{name}"));
    if path.as_os_str().len() > MAX_RUNTIME_DIRECTORY {
        fail!("The temporary directory path is too long for guest control sockets.");
    }
    use std::os::unix::fs::DirBuilderExt;
    let created = fs::DirBuilder::new().mode(0o700).create(&path);
    created.map_err(|error| io_fault(&path, &error))?;
    Ok(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::rc::Rc;

    use futures_util::future::LocalBoxFuture;
    use serde_json::Value;
    use tempfile::TempDir;

    use super::*;
    use crate::notice::Notice;

    struct Clock(Cell<i64>);

    impl Platform for Clock {
        fn now(&self) -> i64 {
            self.0.get()
        }
        fn random(&self, out: &mut [u8]) {
            getrandom::fill(out).unwrap();
        }
        fn log(&self, _: &str) {}
        fn spawn(&self, _: LocalBoxFuture<'static, ()>) {}
        fn sleep(&self, _: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(async {})
        }
        fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
            Box::pin(async { true })
        }
    }

    struct Bundle {
        directory: TempDir,
        state: TempDir,
        clock: Clock,
    }

    impl Bundle {
        fn new(edit: impl FnOnce(&mut Value)) -> Self {
            let (os, arch) = machine().unwrap();
            let mut manifest = json!({
                "os": os, "arch": arch, "archiveSha256": "a".repeat(64),
                "files": [
                    { "path": EMULATOR, "size": 1, "sha256": "b".repeat(64), "executable": true },
                    { "path": FIRMWARE, "size": 1, "sha256": "c".repeat(64) },
                    { "path": BASE_DISK, "size": 1, "sha256": "d".repeat(64) },
                ],
            });
            edit(&mut manifest);
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join("manifest.json"), manifest.to_string()).unwrap();
            fs::write(directory.path().join("guest-bundle.tar.gz"), "archive").unwrap();
            Self {
                directory,
                state: tempfile::tempdir().unwrap(),
                clock: Clock(Cell::new(1_700_000_000_000)),
            }
        }
        fn prepare(&self) -> Result<BattleRuntime> {
            BattleRuntime::prepare(self.directory.path(), self.state.path(), &self.clock)
        }
        fn refusal(&self) -> String {
            self.prepare().err().unwrap().to_string()
        }
    }

    fn collected() -> (Notify, Rc<RefCell<Vec<Notice>>>) {
        let lines = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&lines);
        (Notify::new(move |line| seen.borrow_mut().push(line)), lines)
    }

    #[test]
    fn the_configuration_pins_the_bundle_its_disk_and_a_wall_clock_domain() {
        let bundle = Bundle::new(|_| {});
        let runtime = bundle.prepare().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert!(runtime.directory.as_os_str().len() <= MAX_RUNTIME_DIRECTORY);
        assert_eq!(
            (mode(&runtime.directory), mode(&runtime.config)),
            (0o700, 0o600)
        );
        let path = |name| resolve(&bundle.directory.path().join(name)).unwrap();
        let config: Value = serde_json::from_slice(&fs::read(&runtime.config).unwrap()).unwrap();
        assert_eq!(
            config,
            json!({
                "bundleManifest": path("manifest.json"),
                "bundleArchive": path("guest-bundle.tar.gz"),
                "manifestSha256": sha256_hex(fs::read(path("manifest.json")).unwrap()),
                "sessionImageSha256": "d".repeat(64),
                "runtimeDirectory": runtime.directory,
                "layout": {
                    "emulator": "bin/qemu-system-x86_64",
                    "firmware": "firmware/bios-256k.bin",
                    "baseDisk": "images/al2023-battle.qcow2",
                },
                "imageIds": ["ami-0a1b2c3d4e5f60718"],
                "lifetimeUntilMs": 1_700_000_000_000_i64 + 23 * 3_600_000,
                "clock": {
                    "domain": "tenkacloud-host-wallclock-1",
                    "validFromMs": 1_700_000_000_000_i64 - 1000,
                    "validUntilMs": 1_700_000_000_000_i64 + 23 * 3_600_000,
                },
            })
        );
        // A restart replaces the previous private file and never shares a guest directory.
        let again = bundle.prepare().unwrap();
        assert_eq!(again.config, runtime.config);
        assert_ne!(again.directory, runtime.directory);

        // Guest files are removed only after a clean exit.
        let (notify, lines) = collected();
        runtime.release(false, &notify);
        assert!(runtime.directory.exists());
        assert_eq!(lines.borrow().len(), 1);
        runtime.release(true, &notify);
        again.release(true, &notify);
        assert!(!runtime.directory.exists() && !again.directory.exists());
        assert_eq!(lines.borrow().len(), 1);
    }

    #[test]
    fn an_unsuitable_bundle_is_refused_with_its_path() {
        let other = Bundle::new(|manifest| manifest["os"] = "plan9".into());
        assert!(other.refusal().contains("built for plan9/"));
        let unusable = [
            Bundle::new(|manifest| manifest["files"][2]["executable"] = true.into()),
            Bundle::new(|manifest| manifest["files"][0]["executable"] = false.into()),
            Bundle::new(|manifest| manifest["files"][1]["path"] = "other".into()),
            Bundle::new(|manifest| manifest["archiveSha256"] = "short".into()),
        ];
        for bundle in &unusable {
            let refusal = bundle.refusal();
            assert!(refusal.contains("build_bundle.py"), "{refusal}");
            assert!(refusal.contains(bundle.directory.path().to_str().unwrap()));
        }
        let linked = Bundle::new(|_| {});
        let archive = linked.directory.path().join("guest-bundle.tar.gz");
        fs::remove_file(&archive).unwrap();
        assert!(linked.refusal().contains("build_bundle.py"));
        symlink(linked.directory.path().join("manifest.json"), &archive).unwrap();
        assert!(linked.refusal().contains("build_bundle.py"));

        let occupied = Bundle::new(|_| {});
        fs::create_dir(occupied.state.path().join("battle-runtime.json")).unwrap();
        assert!(occupied.refusal().contains("regular file"));
        let missing = occupied.state.path().join("absent");
        let refused = BattleRuntime::prepare(&missing, occupied.state.path(), &occupied.clock);
        let expected = format!("Battle bundle not found: {}", missing.display());
        assert_eq!(refused.err().unwrap().to_string(), expected);
    }
}
