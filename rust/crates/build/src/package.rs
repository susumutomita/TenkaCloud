//! Packs the executable for a release: with the licenses of what it contains, and a checksum.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tenkacloud_core::js;

use crate::notices::{Component, bundled, copied, crates, notices};
use crate::{Built, parts, simulator};

const MUSL: &str = "Copyright © 2005-2020 Rich Felker, et al.";

fn output_of(command: &mut Command) -> Built<String> {
    let output = command.output()?;
    if !output.status.success() {
        let report = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{command:?} failed: {report}").into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

/// Writes `<directory>/tenkacloud-<release>-<system>-<processor>.tar.gz` and its checksum.
pub fn pack(root: &Path, executable: &Path, directory: &Path) -> Built<PathBuf> {
    let system = match std::env::consts::OS {
        "macos" | "linux" => std::env::consts::OS,
        other => return Err(format!("TenkaCloud does not run on {other}.").into()),
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let name = format!("tenkacloud-{}-{system}-{processor}", release(executable)?);

    let work = tempfile::tempdir()?;
    let content = work.path().join(&name);
    fs::create_dir(&content)?;
    fs::copy(executable, content.join("tenkacloud"))?;
    licenses(root, &content)?;
    let python = root.join("rust/crates/python/assets/notices.txt.gz");
    let python = fs::File::open(python)?;
    let mut text = fs::File::create(content.join("PYTHON-NOTICES.txt"))?;
    std::io::copy(&mut GzDecoder::new(python), &mut text)?;

    fs::create_dir_all(directory)?;
    let file = format!("{name}.tar.gz");
    let archive = directory.join(&file);
    let encoder = GzEncoder::new(fs::File::create(&archive)?, Compression::best());
    let mut builder = tar::Builder::new(encoder);
    builder.append_dir_all(&name, &content)?;
    builder.into_inner()?.finish()?;
    let digest = js::sha256_hex(fs::read(&archive)?);
    let checksum = format!("{digest}  {file}\n");
    fs::write(directory.join(format!("{file}.sha256")), checksum)?;
    Ok(archive)
}

/// Writes the licenses of everything that TenkaCloud is built from, except those of Python.
pub fn licenses(root: &Path, directory: &Path) -> Built<()> {
    let sysroot = output_of(
        Command::new("rustc")
            .args(["--print", "sysroot"])
            .current_dir(root.join("rust")),
    )?;
    let shared = Path::new(&sysroot).join("share/doc/rust");
    fs::copy(root.join("LICENSE"), directory.join("LICENSE"))?;
    let text = notices(components(root, &shared)?)?;
    fs::write(directory.join("THIRD-PARTY-NOTICES.txt"), text)?;
    fs::copy(
        shared.join("COPYRIGHT-library.html"),
        directory.join("RUST-STANDARD-LIBRARY-NOTICES.html"),
    )?;
    Ok(())
}

/// The release that the executable says it is. Refuses one that would not start elsewhere.
fn release(executable: &Path) -> Built<String> {
    let said = output_of(Command::new(executable).arg("--version"))?;
    let named = said
        .strip_prefix("tenkacloud ")
        .and_then(|rest| Some(rest.split_once(',')?.0))
        .filter(|name| *name == "unreleased" || is_version(name));
    let named =
        named.ok_or_else(|| format!("The executable says \"{said}\", which names no release."))?;
    // Linked to a C library, it would only start where that library is at least as new as here.
    if cfg!(target_os = "linux") && needs_loader(&fs::read(executable)?)? {
        return Err("The executable needs shared libraries. Run make tenkacloud.".into());
    }
    Ok(named.to_owned())
}

fn is_version(name: &str) -> bool {
    let Some(numbers) = name.strip_prefix('v') else {
        return false;
    };
    let numbers: Vec<&str> = numbers.split('.').collect();
    let is_number =
        |text: &&str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    numbers.len() == 3 && numbers.iter().all(is_number)
}

/// Whether a 64-bit Linux executable starts only with the loader of a C library, which then has to
/// be at least as new as the one it was linked to. `ldd` cannot tell: for an executable without a
/// loader it succeeds or fails by processor.
fn needs_loader(executable: &[u8]) -> Built<bool> {
    const INTERPRETER: [u8; 4] = [3, 0, 0, 0];
    let read = |at: usize, length: usize| -> Built<usize> {
        let bytes = executable
            .get(at..at + length)
            .ok_or("The file ends too early.")?;
        let value = bytes
            .iter()
            .rev()
            .fold(0, |all, byte| (all << 8) | u64::from(*byte));
        Ok(usize::try_from(value)?)
    };
    if !executable.starts_with(b"\x7fELF\x02\x01") {
        return Err("Not a 64-bit executable for Linux.".into());
    }
    let (table, size, count) = (read(32, 8)?, read(54, 2)?, read(56, 2)?);
    let mut kinds = (0..count).map(|entry| executable.get(table + entry * size..)?.get(..4));
    Ok(kinds.any(|kind| kind == Some(&INTERPRETER)))
}

fn components(root: &Path, shared: &Path) -> Built<Vec<Component>> {
    let rust = root.join("rust");
    let version = output_of(Command::new("rustc").arg("-vV").current_dir(&rust))?;
    let host = version.lines().find_map(|line| line.strip_prefix("host: "));
    // What make tenkacloud builds for.
    let target = host
        .ok_or("rustc names no host.")?
        .replace("-linux-gnu", "-linux-musl");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let metadata = output_of(
        Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(["--filter-platform", &target])
            .args(["--filter-platform", "wasm32-unknown-unknown"])
            .current_dir(&rust),
    )?;
    let own = [
        "tenkacloud",
        "tenkacloud-console",
        "tenkacloud-portal",
        "tenkacloud-worker",
    ];
    let mut components = crates(&serde_json::from_str(&metadata)?, &own)?;
    let console = root.join(".tenkacloud/host-build/application-admin-console");
    let list = fs::read(console.join("third-party-licenses.json"))?;
    components.extend(bundled(serde_json::from_slice(&list)?)?);
    for package in [
        "@cloudscape-design/components",
        "@cloudscape-design/global-styles",
        "swagger-ui-dist",
    ] {
        components.push(copied(&parts::modules(root, &[package])?, package)?);
    }
    let permission = fs::read_to_string(shared.join("licenses/MIT.txt"))?;
    components.push(simulator::component(root, &permission)?);
    if cfg!(target_os = "linux") {
        components.push(Component {
            name: "musl".to_owned(),
            license: "MIT".to_owned(),
            origin: "https://musl.libc.org".to_owned(),
            texts: vec![format!("{MUSL}\n\n{permission}")],
        });
    }
    Ok(components)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{is_version, needs_loader};

    fn executable(segments: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 64 + segments.len() * 56];
        bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
        bytes[32] = 64;
        bytes[54] = 56;
        bytes[56] = u8::try_from(segments.len()).unwrap();
        for (index, kind) in segments.iter().enumerate() {
            bytes[64 + index * 56] = *kind;
        }
        bytes
    }

    #[test]
    fn only_an_executable_that_names_an_interpreter_needs_a_loader() {
        let [load, dynamic, interpreter, header] = [1, 2, 3, 6];
        let needs = |segments: &[u8]| needs_loader(&executable(segments)).unwrap();
        assert!(needs(&[header, interpreter, load, dynamic]));
        // Both static forms: at any address, as on x64, and at a fixed one.
        assert!(!needs(&[load, dynamic]));
        assert!(!needs(&[load]));
    }

    #[test]
    fn anything_but_a_64_bit_executable_for_linux_is_refused() {
        for other in [&b""[..], b"\xcf\xfa\xed\xfe\x07\x00"] {
            let refused = needs_loader(other).unwrap_err().to_string();
            assert_eq!(refused, "Not a 64-bit executable for Linux.");
        }
    }

    #[test]
    fn a_release_is_named_by_three_numbers() {
        for (name, valid) in [
            ("v1.12.0", true),
            ("1.12.0", false),
            ("v1.12", false),
            ("v1..0", false),
        ] {
            assert_eq!(is_version(name), valid, "{name}");
        }
    }
}
