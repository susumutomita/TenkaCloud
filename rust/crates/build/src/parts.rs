//! Finished parts by others: what the pages are made of, and the programs that check this
//! repository.
//!
//! They come from npm's registry, but without a package manager: `parts.json` names each one with
//! the digest of its archive, and nothing in it runs to install it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha512};
use tar::Archive;
use tenkacloud_core::js;

use crate::Built;

const PINNED: &str = include_str!("../parts.json");
const LARGEST: u64 = 128 * 1024 * 1024;
const LONGEST: Duration = Duration::from_secs(600);
const ATTEMPTS: usize = 3;

#[derive(Deserialize)]
struct Part {
    version: String,
    sha512: String,
}

/// The directory in which each of `names` has its own, as JavaScript looks for packages.
pub fn modules(root: &Path, names: &[&str]) -> Built<PathBuf> {
    let edition = &js::sha256_hex(PINNED)[..16];
    let parts = root.join(".tenkacloud/parts").join(edition);
    let modules = parts.join("node_modules");
    let pinned: BTreeMap<String, Part> = serde_json::from_str(PINNED)?;
    for name in names {
        let directory = modules.join(name);
        if directory.exists() {
            continue;
        }
        let part = pinned
            .get(*name)
            .ok_or_else(|| format!("No part is called {name}."))?;
        let archive = download(name, &part.version)?;
        let work = tempfile::tempdir_in(existing(&parts)?)?;
        unpack(&archive, &part.sha512, work.path())
            .map_err(|error| format!("{name} {}: {error}", part.version))?;
        existing(
            directory
                .parent()
                .ok_or("A part has a directory around it.")?,
        )?;
        // Another build may have been faster.
        if let Err(error) = fs::rename(work.path().join("package"), &directory)
            && !directory.exists()
        {
            return Err(error.into());
        }
    }
    Ok(modules)
}

fn existing(directory: &Path) -> io::Result<&Path> {
    fs::create_dir_all(directory)?;
    Ok(directory)
}

fn download(name: &str, version: &str) -> Built<Vec<u8>> {
    eprintln!("Downloading {name} {version}...");
    let file = name.rsplit('/').next().unwrap_or(name);
    fetch(&format!(
        "https://registry.npmjs.org/{name}/-/{file}-{version}.tgz"
    ))
}

/// What is published at `address`. Whoever calls this compares it with a digest.
pub fn fetch(address: &str) -> Built<Vec<u8>> {
    let config = tenkacloud_https::config()?.timeout_global(Some(LONGEST));
    let agent = config.build().new_agent();
    let mut attempt = 1;
    loop {
        let content = agent.get(address).call().and_then(|mut response| {
            let body = response.body_mut().with_config();
            body.limit(LARGEST).read_to_vec()
        });
        match content {
            Ok(content) => return Ok(content),
            Err(error) if attempt == ATTEMPTS => {
                return Err(format!("{address} could not be downloaded: {error}").into());
            }
            Err(_) => attempt += 1,
        }
    }
}

/// Writes nothing of an archive that is not the expected one.
fn unpack(archive: &[u8], expected: &str, directory: &Path) -> Built<()> {
    if STANDARD.encode(Sha512::digest(archive)) != expected {
        return Err("What was downloaded is not what this repository expects.".into());
    }
    Ok(Archive::new(GzDecoder::new(archive)).unpack(directory)?)
}

/// A program for this machine.
pub fn program(root: &Path, name: &str) -> Built<PathBuf> {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        system => system,
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        processor => processor,
    };
    let (part, file) = match name {
        "biome" => ("@biomejs/cli-", "biome"),
        "esbuild" => ("@esbuild/", "bin/esbuild"),
        "rumdl" => ("@rumdl/cli-", "rumdl"),
        _ => return Err(format!("No program is called {name}.").into()),
    };
    let part = format!("{part}{system}-{processor}");
    Ok(modules(root, &[&part])?.join(part).join(file))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::{Digest, Engine, STANDARD, Sha512, unpack};

    #[test]
    fn an_archive_is_only_unpacked_when_it_has_the_expected_digest() {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        archive
            .append_data(&mut header, "package/part.js", &b"part"[..])
            .unwrap();
        let archive = archive.into_inner().unwrap().finish().unwrap();
        let expected = STANDARD.encode(Sha512::digest(&archive));

        let directory = tempfile::tempdir().unwrap();
        let place = directory.path();
        let refused = unpack(&archive[1..], &expected, place).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("not what this repository expects")
        );
        assert_eq!(fs::read_dir(place).unwrap().count(), 0);
        unpack(&archive, &expected, place).unwrap();
        assert_eq!(fs::read(place.join("package/part.js")).unwrap(), b"part");
    }
}
