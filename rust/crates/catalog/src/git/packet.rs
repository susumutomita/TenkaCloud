//! Git's `pkt-line` framing.

use std::io::Read;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::internal;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Packet {
    Data(Vec<u8>),
    /// Ends a message.
    Flush,
    /// Separates sections of a protocol 2 message.
    Delimiter,
}

impl Packet {
    /// A text line without its newline; `None` for a separator.
    pub fn text(&self) -> Result<Option<&str>> {
        let Self::Data(bytes) = self else {
            return Ok(None);
        };
        let text = std::str::from_utf8(bytes)
            .map_err(|error| internal("The Git server sent an invalid line", error))?;
        Ok(Some(text.strip_suffix('\n').unwrap_or(text)))
    }
}

/// Reads one packet. A server-side refusal (`ERR`) becomes an error.
pub(super) fn read(reader: &mut dyn Read) -> Result<Packet> {
    let mut header = [0; 4];
    exact(reader, &mut header)?;
    let length = std::str::from_utf8(&header)
        .ok()
        .and_then(|digits| usize::from_str_radix(digits, 16).ok());
    match length {
        Some(0) => Ok(Packet::Flush),
        Some(1) => Ok(Packet::Delimiter),
        Some(length @ 4..) => {
            let mut data = vec![0; length - 4];
            exact(reader, &mut data)?;
            if let Some(message) = data.strip_prefix(b"ERR ") {
                fail!(
                    "The Git server refused the request: {}",
                    String::from_utf8_lossy(message).trim_end()
                );
            }
            Ok(Packet::Data(data))
        }
        _ => fail!("The Git server sent an invalid packet length"),
    }
}

fn exact(reader: &mut dyn Read, buffer: &mut [u8]) -> Result<()> {
    reader
        .read_exact(buffer)
        .map_err(|error| internal("The Git server's response ended early", error))
}

pub(super) fn line(output: &mut Vec<u8>, text: &str) {
    output.extend_from_slice(format!("{:04x}{text}\n", text.len() + 5).as_bytes());
}

pub(super) const FLUSH: &[u8] = b"0000";
pub(super) const DELIMITER: &[u8] = b"0001";
