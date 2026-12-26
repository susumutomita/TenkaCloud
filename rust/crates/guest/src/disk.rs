//! The disk of a machine: what it has changed on the disk that all begin with, in the format of QEMU.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_files::create_new;

use crate::at;

const CLUSTER_BITS: u32 = 16;
const CLUSTER: usize = 1 << CLUSTER_BITS;
/// What one entry of the first table stands for: a second table, which fills a cluster.
const ENTRY: u64 = (CLUSTER as u64) * (CLUSTER as u64 / 8);

/// Creates an empty disk that is as large as `base`, on top of which QEMU puts it.
pub fn create(base: &Path, disk: &Path) -> Result<()> {
    let mut header = [0; 32];
    let opened = File::open(base).and_then(|mut base| base.read_exact(&mut header));
    opened.map_err(at(base))?;
    if header[..4] != *b"QFI\xfb" {
        fail!("The machine disk has another format.");
    }
    let size = u64::from_be_bytes(header[24..].try_into().expect("eight bytes"));
    let entries = size.div_ceil(ENTRY);
    if entries == 0 || entries > CLUSTER as u64 / 8 {
        fail!("The machine disk has an unsupported size.");
    }
    let offset = |cluster: u64| cluster * CLUSTER as u64;
    let mut bytes = Vec::with_capacity(4 * CLUSTER);
    // Version 3 without a name for the base, encryption or snapshots.
    bytes.extend(b"QFI\xfb");
    bytes.extend(3_u32.to_be_bytes());
    bytes.extend([0; 12]);
    bytes.extend(CLUSTER_BITS.to_be_bytes());
    bytes.extend(size.to_be_bytes());
    bytes.extend(0_u32.to_be_bytes());
    bytes.extend(u32::try_from(entries).expect("few entries").to_be_bytes());
    // Where the first table and the counts of references are.
    bytes.extend(offset(3).to_be_bytes());
    bytes.extend(offset(1).to_be_bytes());
    bytes.extend(1_u32.to_be_bytes());
    bytes.extend([0; 12]);
    bytes.extend([0; 24]);
    // References are counted in 16 bits, and this header has 104 bytes.
    bytes.extend(4_u32.to_be_bytes());
    bytes.extend(104_u32.to_be_bytes());
    bytes.resize(CLUSTER, 0);
    bytes.extend(offset(2).to_be_bytes());
    bytes.resize(2 * CLUSTER, 0);
    // The header, both tables of counts and the first table are in use.
    bytes.extend([0, 1].repeat(4));
    bytes.resize(4 * CLUSTER, 0);
    let written = create_new(disk).and_then(|mut disk| disk.write_all(&bytes));
    written.map_err(at(disk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_as_large_as_its_base() {
        let directory = tempfile::tempdir().unwrap();
        let [base, disk, next] = ["base", "disk", "next"].map(|name| directory.path().join(name));
        let mut header = vec![0; 104];
        header[..4].copy_from_slice(b"QFI\xfb");
        header[24..32].copy_from_slice(&(25_u64 << 30).to_be_bytes());
        std::fs::write(&base, &header).unwrap();
        create(&base, &disk).unwrap();
        let made = std::fs::read(&disk).unwrap();
        assert_eq!(made.len(), 4 * CLUSTER);
        assert_eq!(made[24..32], header[24..32]);
        assert_eq!(made[36..40], 50_u32.to_be_bytes());
        // One can be the base of the next, and none is written twice.
        create(&disk, &next).unwrap();
        create(&base, &disk).unwrap_err();
        std::fs::write(&base, "something else, which is long enough").unwrap();
        create(&base, &directory.path().join("other")).unwrap_err();
    }
}
