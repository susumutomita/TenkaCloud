//! A selected catalog as one file, so a first start needs neither a network nor Git.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tar::{Archive, Builder, EntryType, Header};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use crate::acquire::{AcquisitionError, Imported};
use crate::digest::{compute_content_digest, source_files};
use crate::source::{CatalogLock, from_json};
use crate::store::CatalogStore;
use crate::{internal, io_fault};

const SELECTION: &str = "selected.json";
const SNAPSHOTS: &str = "snapshots";
/// Bounds what a damaged or hostile archive may write before its digests are checked.
const MAX_EXPANDED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_SELECTION_BYTES: u64 = 1024 * 1024;

impl CatalogStore {
    /// Packs the selected editions. Equal selections give equal bytes, whoever builds them.
    pub fn build_archive(&self) -> Result<Vec<u8>> {
        let snapshots = self.selected()?;
        let sources = snapshots.iter().map(|item| item.revision.clone());
        let lock = CatalogLock::succeeding(None, sources.collect());
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::best()));
        append(&mut archive, SELECTION, &serde_json::to_vec(&lock)?)?;
        for revision in lock.all() {
            let directory = self.snapshot_directory(revision.digest());
            for file in source_files(&directory)? {
                let content = fs::read(&file.path).map_err(io_fault("read", &file.path))?;
                let name = format!("{SNAPSHOTS}/{}/{}", revision.digest(), file.relative);
                append(&mut archive, &name, &content)?;
            }
        }
        let encoder = archive.into_inner().map_err(unwritable)?;
        encoder.finish().map_err(unwritable)
    }

    /// Stores and selects the editions of an archive made by [`Self::build_archive`], after
    /// verifying each against its digest. Editions selected before stay available.
    pub fn install_archive(
        &self,
        archive: &[u8],
    ) -> std::result::Result<Vec<Imported>, AcquisitionError> {
        self.mutate(|| {
            let staging = self.staging()?;
            let lock = unpack(archive, staging.path())?;
            for revision in lock.all() {
                let tree = staging.path().join(revision.digest());
                if compute_content_digest(&tree)? != revision.digest() {
                    return Err(AcquisitionError::Other(Fault::internal(
                        "Catalog archive digest mismatch",
                    )));
                }
                self.keep(&tree, revision.digest())?;
            }
            Ok(self.select(lock.sources)?)
        })
    }
}

fn append(archive: &mut Builder<impl Write>, name: &str, content: &[u8]) -> Result<()> {
    let mut header = Header::new_ustar();
    header.set_entry_type(EntryType::Regular);
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    archive
        .append_data(&mut header, name, content)
        .map_err(unwritable)
}

/// Writes `snapshots/*` below `destination` and returns the selection naming them.
fn unpack(archive: &[u8], destination: &Path) -> Result<CatalogLock> {
    let mut archive = Archive::new(GzDecoder::new(archive).take(MAX_EXPANDED_BYTES));
    let mut entries = archive.entries().map_err(unreadable)?;
    let Some(first) = entries.next() else {
        fail!("The catalog archive is empty");
    };
    let mut first = first.map_err(unreadable)?;
    if first.path().map_err(unreadable)?.as_ref() != Path::new(SELECTION)
        || first.size() > MAX_SELECTION_BYTES
    {
        fail!("The catalog archive has no selection");
    }
    let mut selection = String::new();
    first.read_to_string(&mut selection).map_err(unreadable)?;
    for entry in entries {
        let mut entry = entry.map_err(unreadable)?;
        let path = entry.path().map_err(unreadable)?.into_owned();
        let plain = path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        let relative = path.strip_prefix(SNAPSHOTS).ok().filter(|_| plain);
        let Some(relative) = relative.filter(|_| entry.header().entry_type().is_file()) else {
            fail!(
                "The catalog archive has an unexpected entry: {}",
                path.display()
            );
        };
        let target = destination.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_fault("create", parent))?;
        }
        let mut file = fs::File::create_new(&target).map_err(io_fault("create", &target))?;
        std::io::copy(&mut entry, &mut file).map_err(unreadable)?;
    }
    from_json(&selection, "Invalid catalog archive selection")
}

fn unreadable(error: std::io::Error) -> Fault {
    internal("The catalog archive cannot be read", error)
}

fn unwritable(error: std::io::Error) -> Fault {
    internal("The catalog archive cannot be written", error)
}
