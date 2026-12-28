//! TenkaCloudSimulator as this executable carries it: one official release, which is unpacked once
//! and runs in a process of its own.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::{io_fault, is_private_file, lstat, open_read, private_directory};

use crate::assets;

/// What the Simulator keeps in its directory.
pub const STATE: &str = "practice.db";
pub const TOKEN: &str = "simulator-token";
const EXECUTABLE: &str = "tenkacloud-simulator";
/// What SQLite may leave beside a database, and needs to read it again.
const JOURNALS: [&str; 3] = ["", "-journal", "-wal"];

pub struct Simulator {
    pub version: &'static str,
    /// Of the unpacked executable, as its release names it.
    pub sha256: &'static str,
    pub packed: &'static [u8],
}

/// Everything that `from` has, and its digest.
fn copy(from: &mut impl Read, mut to: impl Write) -> io::Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let size = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => size,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        digest.update(&buffer[..size]);
        to.write_all(&buffer[..size])?;
    }
    let digest = digest.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Simulator {
    /// The one of this executable, ready to start with its state in `directory`.
    pub fn embedded(directory: &Path) -> Result<PathBuf> {
        let Some(simulator) = assets::simulator() else {
            fail!(
                "This executable was compiled without TenkaCloudSimulator. Build it with `make tenkacloud`, use a release, or name a Simulator with --simulator-binary. --no-simulator starts without AWS exercises."
            );
        };
        simulator.unpack(directory)
    }

    /// Whether `path` still is what the release published.
    fn is_at(&self, path: &Path) -> Result<bool> {
        let fault = |error: &io::Error| io_fault(path, error);
        let mut file = match open_read(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            opened => opened.map_err(|error| fault(&error))?,
        };
        let stat = file.metadata().map_err(|error| fault(&error))?;
        let intact = is_private_file(&stat) && stat.mode() & 0o700 == 0o700;
        let digest = copy(&mut file, io::sink()).map_err(|error| fault(&error))?;
        Ok(intact && digest == self.sha256)
    }

    /// Unpacks it below `directory`, unless it is there already. Before another release opens the
    /// state for the first time, the state is copied: an older one may not read it any more.
    pub fn unpack(&self, directory: &Path) -> Result<PathBuf> {
        let directory = private_directory(directory)?;
        let releases = private_directory(&directory.join("bin"))?;
        let name = format!("{}-{}", self.version, &self.sha256[..12]);
        let own = releases.join(&name);
        let path = own.join(EXECUTABLE);
        if self.is_at(&path)? {
            return Ok(path);
        }
        let entries = fs::read_dir(&releases).map_err(|error| io_fault(&releases, &error))?;
        let earlier: Vec<PathBuf> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| *path != own && path.join(EXECUTABLE).is_file())
            .collect();
        if lstat(&own)?.is_none() {
            let before = earlier.first().and_then(|path| path.file_name()?.to_str());
            keep_state(&directory, before.unwrap_or("before-the-bundled-release"))?;
        }
        self.write(&releases, &private_directory(&own)?.join(EXECUTABLE))?;
        for release in earlier {
            // It is only in the way of the free space.
            let _ =
                fs::remove_file(release.join(EXECUTABLE)).and_then(|()| fs::remove_dir(release));
        }
        Ok(path)
    }

    /// Nobody finds an executable under its name that is not whole.
    fn write(&self, releases: &Path, path: &Path) -> Result<()> {
        let part = releases.join(format!("{EXECUTABLE}.part"));
        let written = File::options()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&part)
            .and_then(|mut file| {
                let digest = copy(&mut GzDecoder::new(self.packed), &mut file)?;
                file.set_permissions(Permissions::from_mode(0o700))?;
                file.sync_all()?;
                Ok(digest)
            });
        let digest = written.map_err(|error| {
            Fault::internal(format!(
                "TenkaCloudSimulator could not be unpacked to {}: {error}. It needs 120 MB of free space.",
                releases.display()
            ))
        })?;
        if digest != self.sha256 {
            fail!(
                "This executable is damaged: its TenkaCloudSimulator is not the published one. Download or build it again."
            );
        }
        fs::rename(&part, path).map_err(|error| io_fault(path, &error))
    }
}

/// Copies the state, if there is any, to a name that says which release wrote it.
fn keep_state(directory: &Path, before: &str) -> Result<()> {
    if !lstat(&directory.join(STATE))?.is_some_and(|stat| stat.is_file() && stat.len() > 0) {
        return Ok(());
    }
    for journal in JOURNALS {
        let from = directory.join(format!("{STATE}{journal}"));
        if lstat(&from)?.is_none() {
            continue;
        }
        let to = directory.join(format!("{STATE}.{before}.bak{journal}"));
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        let copied = open_read(&from).and_then(|mut from| {
            options
                .open(&to)
                .and_then(|mut to| copy(&mut from, &mut to))
        });
        copied.map_err(|error| io_fault(&to, &error))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tenkacloud_core::js::sha256_hex;

    use super::{Simulator, Write};

    fn release(version: &'static str, content: &str) -> Simulator {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(content.as_bytes()).unwrap();
        Simulator {
            version,
            sha256: sha256_hex(content).leak(),
            packed: packed.finish().unwrap().leak(),
        }
    }

    fn place() -> (tempfile::TempDir, PathBuf) {
        let place = tempfile::tempdir().unwrap();
        let directory = fs::canonicalize(place.path()).unwrap().join("simulator");
        (place, directory)
    }

    fn names(directory: &Path) -> Vec<String> {
        let entries = fs::read_dir(directory).unwrap();
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn it_is_unpacked_once_and_again_only_when_it_has_changed() {
        let (_place, directory) = place();
        let simulator = release("v1.0.0", "one");
        let path = simulator.unpack(&directory).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(
            (fs::read(&path).unwrap(), mode & 0o777),
            (b"one".to_vec(), 0o700)
        );
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(simulator.unpack(&directory).unwrap(), path);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        for (content, mode) in [("another", 0o700), ("one", 0o755), ("one", 0o600)] {
            fs::write(&path, content).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            simulator.unpack(&directory).unwrap();
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(
                (fs::read(&path).unwrap(), mode & 0o777),
                (b"one".to_vec(), 0o700)
            );
        }
        assert_eq!(names(&directory), ["bin"]);
    }

    #[test]
    fn another_release_takes_its_place_and_keeps_a_copy_of_the_state() {
        let (_place, directory) = place();
        release("v1.0.0", "one").unpack(&directory).unwrap();
        fs::write(directory.join("practice.db"), "state of one").unwrap();
        fs::write(directory.join("practice.db-journal"), "journal").unwrap();
        fs::write(directory.join("simulator-token"), "token").unwrap();
        let two = release("v2.0.0", "two");
        let path = two.unpack(&directory).unwrap();
        assert_eq!(names(&directory.join("bin")).len(), 1);
        assert_eq!(fs::read(path).unwrap(), b"two");
        let copy = names(&directory)
            .into_iter()
            .find(|name| name.ends_with(".bak"))
            .unwrap();
        assert!(copy.starts_with("practice.db.v1.0.0-"), "{copy}");
        assert_eq!(fs::read(directory.join(&copy)).unwrap(), b"state of one");
        let journal = directory.join(format!("{copy}-journal"));
        assert_eq!(fs::read(journal).unwrap(), b"journal");
        assert_eq!(
            fs::read(directory.join("practice.db")).unwrap(),
            b"state of one"
        );
        // The state that this release writes is not what the earlier one left.
        fs::write(directory.join("practice.db"), "state of two").unwrap();
        two.unpack(&directory).unwrap();
        assert_eq!(fs::read(directory.join(&copy)).unwrap(), b"state of one");
    }

    #[test]
    fn nothing_that_is_not_the_published_one_can_be_started() {
        let (_place, directory) = place();
        let damaged = Simulator {
            sha256: sha256_hex("one").leak(),
            ..release("v1.0.0", "another")
        };
        let refused = damaged.unpack(&directory).unwrap_err().to_string();
        assert!(refused.contains("damaged"), "{refused}");
        let own = directory
            .join("bin")
            .join(format!("v1.0.0-{}", &damaged.sha256[..12]));
        assert!(names(&own).is_empty());

        let (_place, directory) = place();
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        let shared = release("v1.0.0", "one").unpack(&directory).unwrap_err();
        assert!(shared.to_string().contains("readable by other users"));
    }
}
