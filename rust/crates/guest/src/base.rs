//! What all machines have in common: the QEMU of this computer, and the disk that they begin with.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::hex;
use tokio::sync::OnceCell;
use tokio::task::spawn_blocking;

use crate::{at, gone};

const QEMU: &str = "qemu-system-x86_64";

/// The QEMU that a terminal of this user finds as well.
pub fn qemu() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut found = std::env::split_paths(&path).map(|directory| directory.join(QEMU));
    match found.find(|path| path.is_absolute() && path.is_file()) {
        Some(path) => Ok(path),
        None => fail!(
            "Virtual machines need QEMU ({QEMU}). Install it first, on Debian and Ubuntu with: sudo apt install qemu-system-x86, or on macOS with: brew install qemu"
        ),
    }
}

pub struct Base {
    pub qemu: PathBuf,
    pub disk: PathBuf,
    digest: OnceCell<String>,
}

impl Base {
    pub fn new(disk: &Path) -> Result<Self> {
        let disk = std::fs::canonicalize(disk).map_err(at(disk))?;
        Ok(Self {
            qemu: qemu()?,
            disk,
            digest: OnceCell::new(),
        })
    }

    /// Tells the disk from every other. It is read as a whole, once.
    pub async fn digest(&self) -> Result<&str> {
        let read = || async {
            let disk = self.disk.clone();
            let digest = spawn_blocking(move || digest(&disk));
            digest.await.map_err(gone)?
        };
        self.digest.get_or_try_init(read).await.map(String::as_str)
    }
}

pub fn digest(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    let mut file = File::open(path).map_err(at(path))?;
    let mut buffer = [0_u8; 8192];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => digest.update(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(at(path)(error)),
        }
    }
    Ok(hex(&digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::digest;
    use tenkacloud_core::js::sha256_hex;

    #[test]
    fn a_disk_digest_includes_the_last_partial_block() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let disk = directory.path().join("disk");
        for length in [0, 8192, 16385] {
            let bytes = vec![0x5a; length];
            std::fs::write(&disk, &bytes).expect("write sample disk");
            assert_eq!(digest(&disk).expect("read sample disk"), sha256_hex(bytes));
        }
        assert!(digest(&directory.path().join("missing")).is_err());
    }
}
