//! The archive that AWS Lambda unpacks: the executable, and the problems that it serves.

use std::io::Write;
use std::path::Path;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_files::io_fault;

/// The same files always make the same archive.
#[derive(Default)]
pub struct Zip {
    content: Vec<u8>,
    directory: Vec<u8>,
    files: u16,
}

fn too_large(_: impl Sized) -> Fault {
    Fault::internal("The package is too large for AWS Lambda.")
}

impl Zip {
    pub fn add(&mut self, name: &str, executable: bool, content: &[u8]) -> Result<()> {
        let mut crc = Crc::new();
        crc.update(content);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        let packed = encoder.write_all(content).and_then(|()| encoder.finish());
        let packed = packed.map_err(|error| Fault::internal(error.to_string()))?;
        let size = |length: usize| u32::try_from(length).map_err(too_large);
        let start = size(self.content.len())?;

        let mut entry = Vec::new();
        // What it takes to unpack it, that its name is UTF-8, how it is packed, and the first
        // moment that the format knows.
        for field in [20_u16, 1 << 11, 8, 0, (1 << 5) | 1] {
            entry.extend(field.to_le_bytes());
        }
        for field in [crc.sum(), size(packed.len())?, size(content.len())?] {
            entry.extend(field.to_le_bytes());
        }
        let length = u16::try_from(name.len()).map_err(too_large)?;
        entry.extend(length.to_le_bytes());
        entry.extend([0; 2]);

        self.content.extend(b"PK\x03\x04");
        self.content.extend(&entry);
        self.content.extend(name.as_bytes());
        self.content.extend(packed);

        self.directory.extend(b"PK\x01\x02");
        // Its attributes are those of Unix.
        self.directory.extend(((3_u16 << 8) | 20).to_le_bytes());
        self.directory.extend(entry);
        self.directory.extend([0; 6]);
        let mode: u32 = if executable { 0o100_755 } else { 0o100_644 };
        self.directory.extend((mode << 16).to_le_bytes());
        self.directory.extend(start.to_le_bytes());
        self.directory.extend(name.as_bytes());
        self.files = self.files.checked_add(1).ok_or(()).map_err(too_large)?;
        Ok(())
    }

    /// Every file below `directory`, as `{name}/…`.
    pub fn add_directory(&mut self, name: &str, directory: &Path) -> Result<()> {
        let failed = |error| io_fault(directory, &error);
        let entries = std::fs::read_dir(directory).map_err(failed)?;
        let entries: std::io::Result<Vec<_>> = entries.collect();
        let mut entries = entries.map_err(failed)?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = format!("{name}/{}", entry.file_name().to_string_lossy());
            if entry.file_type().map_err(failed)?.is_dir() {
                self.add_directory(&name, &path)?;
            } else {
                let content = std::fs::read(&path).map_err(|error| io_fault(&path, &error))?;
                self.add(&name, false, &content)?;
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>> {
        let Self {
            mut content,
            directory,
            files,
        } = self;
        let place = [directory.len(), content.len()];
        content.extend(directory);
        content.extend(b"PK\x05\x06\0\0\0\0");
        content.extend([files.to_le_bytes(), files.to_le_bytes()].concat());
        for part in place {
            content.extend(u32::try_from(part).map_err(too_large)?.to_le_bytes());
        }
        content.extend([0; 2]);
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The acceptance test unpacks one. Here it is enough that a package has the same name again.
    #[test]
    fn the_same_files_make_the_same_archive() -> Result<()> {
        let home = tempfile::tempdir().map_err(|_| Fault::internal("directory"))?;
        for (name, content) in [("b", "ja"), ("a", &"long ".repeat(1_000))] {
            let path = home.path().join(name);
            std::fs::write(&path, content).map_err(|error| io_fault(&path, &error))?;
        }
        let archive = || {
            let mut zip = Zip::default();
            zip.add("bootstrap", true, b"\x7fELF")?;
            zip.add_directory("store", home.path())?;
            zip.finish()
        };
        let packed = archive()?;
        assert!(packed.len() < 1_000 && packed == archive()?);
        Ok(())
    }
}
