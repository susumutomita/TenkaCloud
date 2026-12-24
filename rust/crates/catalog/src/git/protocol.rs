//! The two requests a catalog needs from `git-upload-pack`: list refs, and send one commit.

use std::io::Read;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use url::Url;

use super::packet::{self, DELIMITER, FLUSH, Packet};
use crate::https::Transport;
use crate::internal;
use crate::source::is_hex;

const SERVICE: &str = "git-upload-pack";
const AGENT: &str = "agent=tenkacloud-host";
/// A catalog is text and small assets; more than this is refused instead of exhausting memory.
const MAX_PACK_BYTES: usize = 512 * 1024 * 1024;

pub(super) struct Session<'a> {
    transport: &'a dyn Transport,
    /// The repository after any redirect of the first request.
    repository: Url,
    dialect: Dialect,
}

enum Dialect {
    /// Protocol 2, as current servers speak it.
    Current { shallow: bool },
    /// Protocol 0: the first response already lists every ref.
    Original {
        references: Vec<(String, String)>,
        capabilities: Vec<String>,
    },
}

impl<'a> Session<'a> {
    pub fn open(transport: &'a dyn Transport, repository: &Url) -> Result<Self> {
        let url = endpoint(repository, "info/refs", Some(SERVICE));
        let reply = transport.get(&url)?;
        if reply.content_type != format!("application/x-{SERVICE}-advertisement") {
            fail!("The repository does not offer Git's smart HTTP protocol");
        }
        let mut body = reply.body;
        let mut first = packet::read(&mut body)?;
        if first.text()? == Some(&format!("# service={SERVICE}")) {
            if packet::read(&mut body)? != Packet::Flush {
                fail!("The Git server sent an unexpected advertisement");
            }
            first = packet::read(&mut body)?;
        }
        let dialect = if first.text()? == Some("version 2") {
            current(&mut body)?
        } else {
            original(first, &mut body)?
        };
        Ok(Self {
            transport,
            repository: advertised_repository(&reply.url)?,
            dialect,
        })
    }

    /// `(commit, name)` for each of `names` the repository has. A name ending in `^{}` is the
    /// commit an annotated tag points at.
    pub fn references(&self, names: &[String]) -> Result<Vec<(String, String)>> {
        let mut rows = match &self.dialect {
            Dialect::Original { references, .. } => references.clone(),
            Dialect::Current { .. } => self.list_references(names)?,
        };
        rows.retain(|(_, name)| names.contains(name));
        Ok(rows)
    }

    fn list_references(&self, names: &[String]) -> Result<Vec<(String, String)>> {
        let mut request = Vec::new();
        packet::line(&mut request, "command=ls-refs");
        packet::line(&mut request, AGENT);
        packet::line(&mut request, "object-format=sha1");
        request.extend_from_slice(DELIMITER);
        packet::line(&mut request, "peel");
        for name in names.iter().filter(|name| !name.ends_with("^{}")) {
            packet::line(&mut request, &format!("ref-prefix {name}"));
        }
        request.extend_from_slice(FLUSH);
        let mut body = self.post(request)?;
        let mut rows = Vec::new();
        loop {
            let packet = packet::read(&mut body)?;
            let Some(row) = packet.text()? else {
                return Ok(rows);
            };
            let mut fields = row.split(' ');
            let commit = checked_object(fields.next())?;
            let Some(name) = fields.next() else {
                fail!("The Git server sent an invalid ref");
            };
            rows.push((commit, name.to_owned()));
            for peeled in fields.filter_map(|field| field.strip_prefix("peeled:")) {
                rows.push((checked_object(Some(peeled))?, format!("{name}^{{}}")));
            }
        }
    }

    /// The pack holding exactly `commit`, its trees and its files, without history.
    pub fn pack(&self, commit: &str) -> Result<Vec<u8>> {
        match &self.dialect {
            Dialect::Current { shallow } => self.current_pack(commit, *shallow),
            Dialect::Original { capabilities, .. } => self.original_pack(commit, capabilities),
        }
    }

    fn current_pack(&self, commit: &str, shallow: bool) -> Result<Vec<u8>> {
        let mut request = Vec::new();
        packet::line(&mut request, "command=fetch");
        packet::line(&mut request, AGENT);
        packet::line(&mut request, "object-format=sha1");
        request.extend_from_slice(DELIMITER);
        packet::line(&mut request, "no-progress");
        packet::line(&mut request, "ofs-delta");
        packet::line(&mut request, &format!("want {commit}"));
        if shallow {
            packet::line(&mut request, "deepen 1");
        }
        packet::line(&mut request, "done");
        request.extend_from_slice(FLUSH);
        let mut body = self.post(request)?;
        loop {
            let packet = packet::read(&mut body)?;
            if packet == Packet::Flush {
                fail!("The Git server did not send the requested commit");
            }
            // Other sections only describe history, which a pinned snapshot does not use.
            if packet.text().ok().flatten() == Some("packfile") {
                return side_band(&mut body);
            }
        }
    }

    fn original_pack(&self, commit: &str, capabilities: &[String]) -> Result<Vec<u8>> {
        let has = |name: &str| capabilities.iter().any(|capability| capability == name);
        let mut want = format!("want {commit}");
        for name in ["side-band-64k", "ofs-delta", "no-progress", "shallow"] {
            if has(name) {
                want.push_str(&format!(" {name}"));
            }
        }
        let mut request = Vec::new();
        packet::line(&mut request, &format!("{want} {AGENT}"));
        if has("shallow") {
            packet::line(&mut request, "deepen 1");
        }
        request.extend_from_slice(FLUSH);
        packet::line(&mut request, "done");
        let mut body = self.post(request)?;
        while packet::read(&mut body)?.text()? != Some("NAK") {}
        if has("side-band-64k") {
            return side_band(&mut body);
        }
        let mut pack = Vec::new();
        body.take(MAX_PACK_BYTES as u64 + 1)
            .read_to_end(&mut pack)
            .map_err(|error| internal("The catalog download was interrupted", error))?;
        checked_size(pack.len())?;
        Ok(pack)
    }

    fn post(&self, request: Vec<u8>) -> Result<Box<dyn Read>> {
        let url = endpoint(&self.repository, SERVICE, None);
        let current = matches!(self.dialect, Dialect::Current { .. });
        let reply = self.transport.post(
            &url,
            &format!("application/x-{SERVICE}-request"),
            current,
            request,
        )?;
        if reply.content_type != format!("application/x-{SERVICE}-result") {
            fail!("The Git server sent an unexpected response");
        }
        Ok(reply.body)
    }
}

fn current(body: &mut dyn Read) -> Result<Dialect> {
    let mut fetch = None;
    loop {
        let packet = packet::read(body)?;
        let Some(capability) = packet.text()? else {
            break;
        };
        let (name, value) = capability.split_once('=').unwrap_or((capability, ""));
        match name {
            "fetch" => fetch = Some(value.split(' ').any(|feature| feature == "shallow")),
            "object-format" => checked_format(value)?,
            _ => {}
        }
    }
    match fetch {
        Some(shallow) => Ok(Dialect::Current { shallow }),
        None => fail!("The Git server does not support fetching"),
    }
}

fn original(first: Packet, body: &mut dyn Read) -> Result<Dialect> {
    let mut references = Vec::new();
    let mut capabilities = Vec::new();
    let mut packet = first;
    while let Some(row) = packet.text()? {
        let (row, advertised) = row.split_once('\0').unwrap_or((row, ""));
        for capability in advertised.split(' ').filter(|name| !name.is_empty()) {
            if let Some(format) = capability.strip_prefix("object-format=") {
                checked_format(format)?;
            }
            capabilities.push(capability.to_owned());
        }
        let Some((object, name)) = row.split_once(' ') else {
            fail!("The Git server sent an unexpected advertisement");
        };
        references.push((checked_object(Some(object))?, name.to_owned()));
        packet = packet::read(body)?;
    }
    Ok(Dialect::Original {
        references,
        capabilities,
    })
}

fn checked_format(format: &str) -> Result<()> {
    if format != "sha1" {
        fail!("Git object format {format} is not supported; use a SHA-1 repository");
    }
    Ok(())
}

fn checked_object(value: Option<&str>) -> Result<String> {
    match value.filter(|value| is_hex(value, 40)) {
        Some(value) => Ok(value.to_ascii_lowercase()),
        None => fail!("The Git server sent an invalid object name"),
    }
}

/// Pack bytes arrive on band 1, progress on band 2 and a fatal server error on band 3.
fn side_band(body: &mut dyn Read) -> Result<Vec<u8>> {
    let mut pack = Vec::new();
    loop {
        let Packet::Data(data) = packet::read(body)? else {
            return Ok(pack);
        };
        match data.split_first() {
            Some((1, bytes)) => {
                checked_size(pack.len() + bytes.len())?;
                pack.extend_from_slice(bytes);
            }
            Some((2, _)) => {}
            Some((3, message)) => fail!(
                "The Git server stopped the download: {}",
                String::from_utf8_lossy(message).trim_end()
            ),
            _ => fail!("The Git server sent an invalid side band"),
        }
    }
}

fn checked_size(bytes: usize) -> Result<()> {
    if bytes > MAX_PACK_BYTES {
        fail!("The catalog repository is larger than {MAX_PACK_BYTES} bytes");
    }
    Ok(())
}

fn endpoint(repository: &Url, path: &str, service: Option<&str>) -> Url {
    let mut url = repository.clone();
    url.set_path(&format!("{}/{path}", url.path().trim_end_matches('/')));
    url.set_query(service.map(|name| format!("service={name}")).as_deref());
    url.set_fragment(None);
    url
}

/// A redirect may move the repository, but must still answer as its `info/refs`.
fn advertised_repository(answered: &Url) -> Result<Url> {
    let mut url = answered.clone();
    let Some(path) = url.path().strip_suffix("/info/refs").map(str::to_owned) else {
        fail!("The Git server redirected to an unexpected address");
    };
    url.set_path(&path);
    url.set_query(None);
    Ok(url)
}
