//! What each provider is given of a problem's directory, as events pin it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use serde_json::{Value, json};
use tenkacloud_catalog::{RuntimeTarget, problem_file};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::io_fault;

/// Every event keeps the whole module.
const MODULE_BYTES: usize = 256 * 1024;
const TEMPLATE_BYTES: usize = 1024 * 1024;
const COMPILER: &str = "bicep";

fn entry(directory: &Path, target: &RuntimeTarget) -> Result<PathBuf> {
    let Some(path) = problem_file(directory, &target.entry) else {
        fail!(
            "{} names no file of the problem: {}",
            target.provider,
            target.entry
        );
    };
    Ok(path)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|error| io_fault(path, &error))
}

fn object(path: &Path, content: &[u8]) -> Result<Value> {
    let value = serde_json::from_slice::<Value>(content).ok();
    let Some(value) = value.filter(Value::is_object) else {
        fail!("{} is not a JSON object", path.display());
    };
    Ok(value)
}

/// The part of a target that its provider gets, for a provider other than AWS.
pub(super) fn body(target: &RuntimeTarget, directory: &Path) -> Result<Value> {
    let path = entry(directory, target)?;
    match (target.provider.as_str(), target.engine.as_str()) {
        ("gcp", "infra-manager") => {
            let module = module(&path)?;
            if module.len() > MODULE_BYTES {
                fail!("its Terraform module is larger than {MODULE_BYTES} bytes");
            }
            Ok(json!({ "blueprint": STANDARD.encode(module) }))
        }
        ("azure", "bicep") => Ok(json!({ "template": template(&path)? })),
        ("sakura", "apprun") => {
            let application = object(&path, &read(&path)?)?;
            let components = application["components"].as_array();
            if components.is_none_or(Vec::is_empty) {
                fail!("its AppRun application has no component");
            }
            Ok(json!({ "application": application }))
        }
        (provider, engine) => fail!("nobody here operates {provider}/{engine}"),
    }
}

/// The files of a Terraform module, by their place in it.
fn files(directory: &Path, inside: &str, found: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let fault = |error: &std::io::Error| io_fault(directory, error);
    for each in fs::read_dir(directory).map_err(|error| fault(&error))? {
        let each = each.map_err(|error| fault(&error))?;
        let Ok(name) = each.file_name().into_string() else {
            fail!("its Terraform module has a file name that is not UTF-8");
        };
        let kind = each.file_type().map_err(|error| fault(&error))?;
        let place = format!("{inside}{name}");
        if kind.is_dir() {
            files(&each.path(), &format!("{place}/"), found)?;
        } else if kind.is_file() {
            found.push((place, each.path()));
        } else {
            fail!("its Terraform module has a link: {place}");
        }
    }
    Ok(())
}

/// A zip archive of the module. The same files always give the same bytes.
fn module(path: &Path) -> Result<Vec<u8>> {
    let mut found = Vec::new();
    if path.is_dir() {
        files(path, "", &mut found)?;
    } else {
        let name = path.file_name().and_then(|name| name.to_str());
        found.push((name.unwrap_or("main.tf").to_owned(), path.to_owned()));
    }
    found.sort();
    if !found.iter().any(|(name, _)| name.ends_with(".tf")) {
        fail!("its Terraform module has no .tf file");
    }
    let content = found.into_iter();
    let content = content.map(|(name, path)| Ok((name, read(&path)?)));
    zip(&content.collect::<Result<Vec<_>>>()?)
}

fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let size = |length: usize| {
        u32::try_from(length).map_err(|_| Fault::internal("its Terraform module is too large"))
    };
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    for (name, content) in files {
        let mut sum = Crc::new();
        sum.update(content);
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::best());
        let packed = packed.write_all(content).and_then(|()| packed.finish());
        let packed = packed.map_err(|error| Fault::internal(error.to_string()))?;
        // What both headers of a file say: the version, UTF-8 names, deflate and 1 January 1980.
        let mut header = Vec::new();
        for value in [20_u16, 1 << 11, 8, 0, 0x21] {
            header.extend(value.to_le_bytes());
        }
        for value in [sum.sum(), size(packed.len())?, size(content.len())?] {
            header.extend(value.to_le_bytes());
        }
        let Ok(length) = u16::try_from(name.len()) else {
            fail!("its Terraform module has a file name that is too long");
        };
        header.extend(length.to_le_bytes());
        header.extend(0_u16.to_le_bytes());

        let offset = size(archive.len())?;
        archive.extend(b"PK\x03\x04");
        archive.extend(&header);
        archive.extend(name.as_bytes());
        archive.extend(packed);

        directory.extend(b"PK\x01\x02");
        directory.extend(20_u16.to_le_bytes());
        directory.extend(header);
        // No comment, on the first disk, and no attributes.
        directory.extend([0_u8; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let Ok(count) = u16::try_from(files.len()) else {
        fail!("its Terraform module has too many files");
    };
    let offset = size(archive.len())?;
    let length = size(directory.len())?;
    archive.extend(directory);
    archive.extend(b"PK\x05\x06");
    archive.extend([0_u8; 4]);
    archive.extend(count.to_le_bytes());
    archive.extend(count.to_le_bytes());
    archive.extend(length.to_le_bytes());
    archive.extend(offset.to_le_bytes());
    archive.extend(0_u16.to_le_bytes());
    Ok(archive)
}

/// An ARM template: written as JSON, or compiled from Bicep on this machine.
fn template(path: &Path) -> Result<Value> {
    let content = match path.extension().and_then(|extension| extension.to_str()) {
        Some("json") => read(path)?,
        Some("bicep") => compile(path)?,
        _ => fail!("its Azure template is neither a .json nor a .bicep file"),
    };
    if content.len() > TEMPLATE_BYTES {
        fail!("its Azure template is larger than {TEMPLATE_BYTES} bytes");
    }
    let template = object(path, &content)?;
    let resources = &template["resources"];
    if !template["$schema"].is_string() || !(resources.is_array() || resources.is_object()) {
        fail!("its Azure template has no $schema or no resources");
    }
    Ok(template)
}

/// Modules of a registry are not fetched: what is deployed has to be part of the problem.
fn compile(path: &Path) -> Result<Vec<u8>> {
    let compiled = Command::new(COMPILER)
        .args(["build", "--stdout", "--no-restore"])
        .arg(path)
        .output();
    let compiled = match compiled {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fail!(
            "its Azure template is written in Bicep, and there is no {COMPILER} command on this machine to compile it"
        ),
        Err(error) => fail!("{COMPILER} could not be started: {error}"),
        Ok(compiled) => compiled,
    };
    if !compiled.status.success() {
        let why = String::from_utf8_lossy(&compiled.stderr);
        let why = why.lines().take(5).collect::<Vec<_>>().join(" ");
        fail!("{COMPILER} did not compile its Azure template: {why}");
    }
    Ok(compiled.stdout)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use flate2::read::DeflateDecoder;

    use super::*;

    #[test]
    fn the_same_module_is_always_the_same_archive()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        fs::create_dir(root.join("parts"))?;
        let source = "resource \"google_project\" \"it\" {}\n".repeat(20);
        fs::write(root.join("parts/net.tf"), "# net\n")?;
        fs::write(root.join("main.tf"), &source)?;
        let archive = module(root)?;
        assert_eq!(archive, module(root)?);

        // The first file, by what its own header says of it.
        let number = |at: usize| {
            let bytes = [
                archive[at],
                archive[at + 1],
                archive[at + 2],
                archive[at + 3],
            ];
            u32::from_le_bytes(bytes) as usize
        };
        assert_eq!(&archive[30..37], b"main.tf");
        let packed = &archive[37..37 + number(18)];
        let mut content = String::new();
        DeflateDecoder::new(packed).read_to_string(&mut content)?;
        assert_eq!(
            (content.as_str(), number(22)),
            (source.as_str(), source.len())
        );
        // The end names two files, and where their directory begins.
        let end = archive.len() - 22;
        assert_eq!(&archive[end + 10..end + 12], &[2, 0]);
        let central = number(end + 16);
        assert_eq!(&archive[central..central + 4], b"PK\x01\x02");
        assert_eq!(central + number(end + 12), end);

        fs::remove_file(root.join("main.tf"))?;
        fs::remove_file(root.join("parts/net.tf"))?;
        assert!(module(root).is_err());
        Ok(())
    }
}
