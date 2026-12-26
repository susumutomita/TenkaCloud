//! ZIP archives, as far as a function or a library of Python sources needs them.

use std::io::{Read, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::fail;

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END_LENGTH: usize = 22;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// One file of an archive.
pub struct Entry<'a> {
    pub name: &'a str,
    /// Of the file once it is expanded.
    pub size: usize,
    method: u16,
    crc: u32,
    data: &'a [u8],
}

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// A relative path without a way out of the archive.
fn plain(name: &str) -> bool {
    let known = |part: &str| !matches!(part, "" | "." | "..");
    name.len() <= 512 && !name.contains(['\\', '\0', ':']) && name.split('/').all(known)
}

fn entry(archive: &[u8], at: usize) -> Option<(Entry<'_>, u16, usize)> {
    let head = archive.get(at..)?;
    if long(head, 0)? != CENTRAL {
        return None;
    }
    let length = |at| word(head, at).map(usize::from);
    let (name, extra, comment) = (length(28)?, length(30)?, length(32)?);
    let start = usize::try_from(long(head, 42)?).ok()?;
    let local = archive.get(start..)?;
    if long(local, 0)? != LOCAL {
        return None;
    }
    let skip = 30 + usize::from(word(local, 26)?) + usize::from(word(local, 28)?);
    let packed = usize::try_from(long(head, 20)?).ok()?;
    let found = Entry {
        name: str::from_utf8(head.get(46..46 + name)?).ok()?,
        size: usize::try_from(long(head, 24)?).ok()?,
        method: word(head, 10)?,
        crc: long(head, 16)?,
        data: local.get(skip..skip.checked_add(packed)?)?,
    };
    // The kind of the file, where a Unix system wrote the archive.
    let kind = (long(head, 38)? >> 28) as u16;
    Some((found, kind, at + 46 + name + extra + comment))
}

/// The files of an archive; directories are left out, as every path names its own.
pub fn entries(archive: &[u8]) -> Result<Vec<Entry<'_>>> {
    let invalid = || refuse(400, "The code is not a valid ZIP archive.");
    let from = archive
        .len()
        .saturating_sub(END_LENGTH + usize::from(u16::MAX));
    let last = archive.len().checked_sub(END_LENGTH).ok_or_else(invalid)?;
    let end = (from..=last)
        .rev()
        .find(|at| long(archive, *at) == Some(END));
    let end = end.ok_or_else(invalid)?;
    let count = word(archive, end + 10).ok_or_else(invalid)?;
    let mut at = long(archive, end + 16).ok_or_else(invalid)? as usize;
    let mut files: Vec<Entry<'_>> = Vec::with_capacity(count.into());
    for _ in 0..count {
        let (file, kind, next) = entry(archive, at).ok_or_else(invalid)?;
        at = next;
        let directory = file.name.strip_suffix('/');
        // 8 is a regular file, 4 a directory; other systems leave 0.
        let known = matches!(kind, 0 | 8) || (kind == 4 && directory.is_some());
        if !known || !plain(directory.unwrap_or(file.name)) {
            return Err(invalid());
        }
        if directory.is_none() {
            files.push(file);
        }
    }
    Ok(files)
}

impl Entry<'_> {
    pub fn read(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        match self.method {
            STORED => data.extend_from_slice(self.data),
            DEFLATED => {
                let limit = self.size as u64 + 1;
                let mut expanded = DeflateDecoder::new(self.data).take(limit);
                if expanded.read_to_end(&mut data).is_err() {
                    fail!("{} is damaged.", self.name);
                }
            }
            _ => return Err(refuse(400, "The code has files packed in an unknown way.")),
        }
        let mut crc = Crc::new();
        crc.update(&data);
        if data.len() != self.size || crc.sum() != self.crc {
            return Err(refuse(
                400,
                format!("{} is damaged in the ZIP archive.", self.name),
            ));
        }
        Ok(data)
    }
}

/// An archive with these files.
pub fn pack(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let (mut archive, mut central) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut deflated = DeflateEncoder::new(Vec::new(), Compression::best());
        let deflated = deflated.write_all(data).and_then(|()| deflated.finish());
        let deflated = deflated.map_err(|error| Fault::internal(error.to_string()))?;
        let mut crc = Crc::new();
        crc.update(data);
        // What both headers have in common: version, flags, method, time, date, digest and lengths.
        let mut common = Vec::new();
        for value in [20, 0, DEFLATED, 0, 0x21] {
            common.extend(value.to_le_bytes());
        }
        for value in [crc.sum(), deflated.len() as u32, data.len() as u32] {
            common.extend(value.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0; 2]);

        let start = archive.len() as u32;
        archive.extend(LOCAL.to_le_bytes());
        archive.extend(&common);
        archive.extend(name.as_bytes());
        archive.extend(deflated);
        central.extend(CENTRAL.to_le_bytes());
        central.extend(20_u16.to_le_bytes());
        central.extend(&common);
        // No comment, first disk, no attributes.
        central.extend([0; 10]);
        central.extend(start.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (at, count) = (archive.len() as u32, (files.len() as u16).to_le_bytes());
    archive.extend(&central);
    archive.extend(END.to_le_bytes());
    archive.extend([0; 4]);
    archive.extend(count);
    archive.extend(count);
    archive.extend((central.len() as u32).to_le_bytes());
    archive.extend(at.to_le_bytes());
    archive.extend([0; 2]);
    Ok(archive)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn files_are_read_back() {
        let files: [(&str, &[u8]); 3] = [
            ("index.py", b"x = 1\n"),
            ("a/b.txt", b""),
            ("c", &[7; 9000]),
        ];
        let archive = pack(&files).unwrap();
        let read = entries(&archive).unwrap();
        let read: Vec<_> = read
            .iter()
            .map(|file| (file.name, file.read().unwrap()))
            .collect();
        assert_eq!(read, files.map(|(name, data)| (name, data.to_vec())));
    }

    #[test]
    fn what_is_damaged_or_leads_elsewhere_is_refused() {
        for name in ["../index.py", "/etc/passwd", "a//b.py", "a\\b.py", "./x.py"] {
            assert!(entries(&pack(&[(name, b"")]).unwrap()).is_err(), "{name}");
        }
        let archive = pack(&[("index.py", b"x = 1\n")]).unwrap();
        for cut in 0..archive.len() {
            assert!(entries(&archive[..cut]).is_err(), "{cut}");
        }
        for at in 38..44 {
            let mut changed = archive.clone();
            changed[at] ^= 0x40;
            let read = entries(&changed).and_then(|files| files[0].read());
            assert!(read.is_err(), "{at}");
        }
    }
}
