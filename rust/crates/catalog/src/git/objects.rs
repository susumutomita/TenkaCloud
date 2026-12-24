//! Reading a pack: every object is named by hashing its bytes, never by what the server claims.

use std::collections::HashMap;
use std::io::Read;

use flate2::bufread::ZlibDecoder;
use sha1_checked::{Digest, Sha1};
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};

use crate::internal;

/// Bounds what a small, highly compressed pack may expand to.
const MAX_EXPANDED_BYTES: usize = 1024 * 1024 * 1024;

pub(super) type ObjectId = [u8; 20];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Commit,
    Tree,
    Blob,
    Tag,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Tree => "tree",
            Self::Blob => "blob",
            Self::Tag => "tag",
        }
    }
}

pub(super) struct Objects(HashMap<ObjectId, (Kind, Vec<u8>)>);

/// What a delta is applied to: an earlier entry of the same pack, or an object by name.
#[derive(PartialEq, Eq, Hash)]
enum Base {
    Offset(usize),
    Name(ObjectId),
}

impl Objects {
    pub fn read(pack: &[u8]) -> Result<Self> {
        let Some((content, trailer)) = pack.split_last_chunk::<20>() else {
            fail!("The Git pack is incomplete");
        };
        if hash(&[content])? != *trailer {
            fail!("The Git pack is damaged");
        }
        let count = match content.get(..12) {
            Some([b'P', b'A', b'C', b'K', 0, 0, 0, 2 | 3, a, b, c, d]) => {
                u32::from_be_bytes([*a, *b, *c, *d])
            }
            _ => fail!("The Git server sent an unsupported pack"),
        };
        let mut pack = Pack {
            content,
            position: 12,
            expanded: 0,
        };
        let mut ready = Vec::new();
        let mut deltas: HashMap<Base, Vec<(usize, Vec<u8>)>> = HashMap::new();
        for _ in 0..count {
            let offset = pack.position;
            match pack.entry()? {
                Entry::Object(kind, data) => ready.push((offset, kind, data)),
                Entry::Delta(base, data) => deltas.entry(base).or_default().push((offset, data)),
            }
        }
        if pack.position != content.len() {
            fail!("The Git pack has trailing data");
        }
        let mut objects = HashMap::new();
        while let Some((offset, kind, data)) = ready.pop() {
            let header = format!("{} {}\0", kind.name(), data.len());
            let name = hash(&[header.as_bytes(), &data])?;
            for base in [Base::Offset(offset), Base::Name(name)] {
                for (offset, delta) in deltas.remove(&base).unwrap_or_default() {
                    let result = apply(&data, &delta)?;
                    pack.expand(result.len())?;
                    ready.push((offset, kind, result));
                }
            }
            objects.insert(name, (kind, data));
        }
        if !deltas.is_empty() {
            fail!("The Git pack refers to objects it does not contain");
        }
        Ok(Self(objects))
    }

    /// An object whose bytes hash to `name`.
    pub fn get(&self, name: &ObjectId, expected: Kind) -> Result<&[u8]> {
        match self.0.get(name) {
            Some((kind, data)) if *kind == expected => Ok(data),
            Some((kind, _)) => fail!(
                "Git object {} is a {}, not a {}",
                js::hex(name),
                kind.name(),
                expected.name()
            ),
            None => fail!("The Git server did not send object {}", js::hex(name)),
        }
    }
}

/// SHA-1 that refuses inputs crafted to collide.
fn hash(parts: &[&[u8]]) -> Result<ObjectId> {
    let mut hash = Sha1::new();
    for part in parts {
        hash.update(part);
    }
    let result = hash.try_finalize();
    if result.has_collision() {
        fail!("A Git object shows signs of a SHA-1 collision attack");
    }
    Ok((*result.hash()).into())
}

pub(super) fn object_id(hex: &str) -> Result<ObjectId> {
    let mut name = [0; 20];
    if hex.len() == 40 && hex.is_ascii() {
        for (index, byte) in name.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
                .map_err(|error| internal("Invalid Git object name", error))?;
        }
        return Ok(name);
    }
    fail!("Invalid Git object name")
}

enum Entry {
    Object(Kind, Vec<u8>),
    Delta(Base, Vec<u8>),
}

struct Pack<'a> {
    content: &'a [u8],
    position: usize,
    expanded: usize,
}

impl Pack<'_> {
    fn byte(&mut self) -> Result<u8> {
        next(self.content, &mut self.position)
    }

    fn expand(&mut self, bytes: usize) -> Result<()> {
        self.expanded = self.expanded.saturating_add(bytes);
        if self.expanded > MAX_EXPANDED_BYTES {
            fail!("The catalog repository expands to more than {MAX_EXPANDED_BYTES} bytes");
        }
        Ok(())
    }

    fn entry(&mut self) -> Result<Entry> {
        let start = self.position;
        let first = self.byte()?;
        let mut size = usize::from(first & 15);
        let mut shift = 4;
        let mut more = first & 128 != 0;
        while more {
            let byte = self.byte()?;
            size = append(size, byte, shift)?;
            shift += 7;
            more = byte & 128 != 0;
        }
        let kind = match first >> 4 & 7 {
            1 => Kind::Commit,
            2 => Kind::Tree,
            3 => Kind::Blob,
            4 => Kind::Tag,
            6 => {
                let distance = self.distance()?;
                let Some(offset) = start.checked_sub(distance) else {
                    fail!("The Git pack has an invalid delta base");
                };
                return Ok(Entry::Delta(Base::Offset(offset), self.inflate(size)?));
            }
            7 => {
                let rest = self.content.get(self.position..).unwrap_or_default();
                let Some(name) = rest.first_chunk::<20>() else {
                    fail!("The Git pack ended early");
                };
                self.position += 20;
                return Ok(Entry::Delta(Base::Name(*name), self.inflate(size)?));
            }
            _ => fail!("The Git pack has an unknown object type"),
        };
        Ok(Entry::Object(kind, self.inflate(size)?))
    }

    fn distance(&mut self) -> Result<usize> {
        let mut byte = self.byte()?;
        let mut value = usize::from(byte & 127);
        while byte & 128 != 0 {
            byte = self.byte()?;
            let Some(next) = value
                .checked_add(1)
                .and_then(|value| value.checked_mul(128))
            else {
                fail!("The Git pack has an invalid delta base");
            };
            value = next + usize::from(byte & 127);
        }
        Ok(value)
    }

    fn inflate(&mut self, size: usize) -> Result<Vec<u8>> {
        self.expand(size)?;
        let rest = self.content.get(self.position..).unwrap_or_default();
        let mut decoder = ZlibDecoder::new(rest);
        let mut data = Vec::new();
        // One byte more than announced also makes the decoder check the stream's end.
        (&mut decoder)
            .take(size as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|error| internal("The Git pack is damaged", error))?;
        if data.len() != size {
            fail!("The Git pack has an object of the wrong size");
        }
        self.position += decoder.total_in() as usize;
        Ok(data)
    }
}

fn next(data: &[u8], position: &mut usize) -> Result<u8> {
    let Some(byte) = data.get(*position) else {
        fail!("The Git pack ended early");
    };
    *position += 1;
    Ok(*byte)
}

/// Adds the low seven bits of `byte` to a little-endian variable-length number.
fn append(value: usize, byte: u8, shift: u32) -> Result<usize> {
    if shift > 42 {
        fail!("The Git pack has an invalid size");
    }
    let bits = u64::from(byte & 127) << shift;
    let result = u64::try_from(value).ok().map(|value| value | bits);
    match result.and_then(|result| usize::try_from(result).ok()) {
        Some(result) => Ok(result),
        None => fail!("The Git pack has an invalid size"),
    }
}

fn apply(base: &[u8], delta: &[u8]) -> Result<Vec<u8>> {
    let mut position = 0;
    let mut size = || -> Result<usize> {
        let (mut value, mut shift) = (0, 0);
        loop {
            let byte = next(delta, &mut position)?;
            value = append(value, byte, shift)?;
            shift += 7;
            if byte & 128 == 0 {
                return Ok(value);
            }
        }
    };
    let (source, target) = (size()?, size()?);
    if source != base.len() || target > MAX_EXPANDED_BYTES {
        fail!("The Git pack has a delta for another object");
    }
    let mut result = Vec::new();
    while position < delta.len() {
        let instruction = next(delta, &mut position)?;
        let chunk = if instruction & 128 != 0 {
            let mut field = |bits: std::ops::Range<u32>| -> Result<usize> {
                let mut value = 0;
                for (index, bit) in bits.enumerate() {
                    if instruction >> bit & 1 != 0 {
                        value |= usize::from(next(delta, &mut position)?) << (8 * index);
                    }
                }
                Ok(value)
            };
            let offset = field(0..4)?;
            let length = match field(4..7)? {
                0 => 0x10000,
                length => length,
            };
            base.get(offset..offset.saturating_add(length))
        } else {
            let start = position;
            position += usize::from(instruction);
            delta.get(start..position).filter(|chunk| !chunk.is_empty())
        };
        let Some(chunk) = chunk.filter(|chunk| result.len() + chunk.len() <= target) else {
            fail!("The Git pack has an invalid delta");
        };
        result.extend_from_slice(chunk);
    }
    if result.len() != target {
        fail!("The Git pack has an invalid delta");
    }
    Ok(result)
}
