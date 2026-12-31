//! A released macOS host can package the matching Linux program without a build.
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use flate2::read::GzDecoder;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_files::{Unreadable, create_new, io_fault, private_directory, read_private};

use super::hosting::architecture;

const LIMIT: u64 = 250 * 1024 * 1024;
const RELEASES: &str = "https://github.com/susumutomita/TenkaCloud/releases/download";

pub(super) fn automatic(system: &str, version: &str, named: bool) -> bool {
    system == "macos" && !named && crate::updates::version(version).is_some()
}

fn cpu(previous: Option<&str>, local: &str) -> Result<(&'static str, &'static str)> {
    match previous.unwrap_or(local) {
        "arm64" | "aarch64" => Ok(("arm64", "arm64")),
        "x86_64" => Ok(("x64", "x86_64")),
        _ => fail!(
            "Unknown Linux architecture. Set --executable to the Linux program of this release."
        ),
    }
}

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>> {
    download(
        tenkacloud_https::config()?,
        url,
        limit,
        Duration::from_secs(60),
    )
}

fn download(
    config: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    url: &str,
    limit: u64,
    idle: Duration,
) -> Result<Vec<u8>> {
    let agent: ureq::Agent = config
        .timeout_resolve(Some(idle))
        .timeout_connect(Some(idle))
        .timeout_per_read(Some(idle))
        .timeout_per_write(Some(idle))
        .max_redirects(5)
        .build()
        .into();
    let failed = |_| {
        Fault::internal(
            "Could not download this release. Check the connection or use --executable.",
        )
    };
    let mut response = agent
        .get(url)
        .header("User-Agent", "TenkaCloud")
        .call()
        .map_err(failed)?;
    if response.status() != 200 {
        fail!("The release download was incomplete.");
    }
    if limit == LIMIT {
        let size = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
            .map_or_else(
                || "about 73 MB".to_owned(),
                |bytes| format!("{bytes} bytes"),
            );
        crate::output::say(format_args!("Downloading the Linux archive ({size})."));
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(failed)
}

fn verify(archive: &[u8], file: &str, sums: &[u8]) -> Result<()> {
    let digest = sha256_hex(archive);
    let expected = format!("{digest}  {file}");
    if !std::str::from_utf8(sums).is_ok_and(|text| text.lines().any(|line| line == expected)) {
        fail!("The Linux archive does not match SHA256SUMS. No deployment started.");
    }
    Ok(())
}

/// Read the expected regular file only. No archive paths are written to the machine.
fn unpack(bytes: &[u8], folder: &str, expected: &str) -> Result<Vec<u8>> {
    let invalid = |_| Fault::internal("The Linux release archive is invalid.");
    let mut archive = tar::Archive::new(GzDecoder::new(bytes).take(LIMIT));
    let wanted = format!("{folder}/tenkacloud");
    for item in archive.entries().map_err(invalid)? {
        let mut entry = item.map_err(invalid)?;
        if entry.path_bytes().as_ref() != wanted.as_bytes()
            || !entry.header().entry_type().is_file()
        {
            continue;
        }
        let size = entry.size();
        let mut program = Vec::new();
        entry.read_to_end(&mut program).map_err(invalid)?;
        if program.len() as u64 != size || architecture(&program)? != expected {
            fail!("The Linux program does not match the service architecture.");
        }
        return Ok(program);
    }
    fail!("No TenkaCloud program in this Linux archive.")
}

pub(super) fn release(home: &Path, previous: Option<&str>) -> Result<(Vec<u8>, &'static str)> {
    obtain(home, crate::command::RELEASE, previous, fetch)
}

fn obtain(
    home: &Path,
    version: &str,
    previous: Option<&str>,
    get: impl Fn(&str, u64) -> Result<Vec<u8>>,
) -> Result<(Vec<u8>, &'static str)> {
    if crate::updates::version(version).is_none() {
        fail!("An unreleased build needs --executable.")
    }
    let (processor, architecture) = cpu(previous, std::env::consts::ARCH)?;
    let folder = format!("tenkacloud-{version}-linux-{processor}");
    let filename = format!("{folder}.tar.gz");
    let base = format!("{RELEASES}/{version}");
    let sums = get(&format!("{base}/SHA256SUMS"), 128 * 1024)?;
    let directory = private_directory(&home.join("executables").join(version))?;
    let path = directory.join(&filename);
    let (archive, fresh) = match read_private(&path, LIMIT) {
        Ok(bytes) => (bytes, false),
        Err(Unreadable::Missing) => (get(&format!("{base}/{filename}"), LIMIT)?, true),
        Err(_) => fail!("Cannot safely read {}.", path.display()),
    };
    verify(&archive, &filename, &sums)?;
    let program = unpack(&archive, &folder, architecture)?;
    if fresh {
        let temp = directory.join(format!(".{filename}.{}", std::process::id()));
        let mut out = create_new(&temp).map_err(|e| io_fault(&temp, &e))?;
        if let Err(error) = out
            .write_all(&archive)
            .and_then(|_| out.sync_all())
            .and_then(|_| std::fs::rename(&temp, &path))
        {
            let _ = std::fs::remove_file(&temp);
            return Err(io_fault(&path, &error));
        }
    }
    Ok((program, architecture))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_resets_the_timeout_but_stalls_and_interruptions_fail() {
        use std::net::TcpListener;
        use std::thread;
        let receive = |size: usize, pauses: Vec<u64>| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/archive", listener.local_addr().unwrap());
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                assert!(stream.read(&mut request).unwrap() > 0);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").unwrap();
                for pause in pauses {
                    thread::sleep(Duration::from_millis(pause));
                    if stream.write_all(b"x").is_err() {
                        break;
                    }
                }
            });
            let result = download(
                ureq::Agent::config_builder().proxy(None),
                &url,
                LIMIT,
                Duration::from_millis(500),
            );
            server.join().unwrap();
            result
        };
        assert_eq!(receive(8, vec![100; 8]).unwrap(), b"xxxxxxxx");
        assert!(receive(2, vec![0, 800]).is_err());
        assert!(receive(2, vec![0]).is_err());
    }

    #[test]
    fn only_released_macs_without_an_override_fetch_linux() {
        assert!(automatic("macos", "v3.2.0", false));
        assert!(!automatic("linux", "v3.2.0", false));
        assert!(!automatic("macos", "v3.2.0", true));
        assert!(!automatic("macos", "unreleased", false));
        assert_eq!(cpu(Some("x86_64"), "aarch64").unwrap(), ("x64", "x86_64"));
        assert_eq!(cpu(None, "aarch64").unwrap(), ("arm64", "arm64"));
    }

    #[test]
    fn failed_or_wrong_download_never_reaches_the_cache() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            obtain(root.path(), "unreleased", None, |_, _| panic!(
                "must not fetch"
            ))
            .is_err()
        );
        assert!(obtain(root.path(), "v3.2.0", None, |_, _| fail!("offline")).is_err());
        assert!(obtain(root.path(), "v3.2.0", None, |_, _| Ok(b"wrong".to_vec())).is_err());
        assert_eq!(
            std::fs::read_dir(root.path().join("executables/v3.2.0"))
                .unwrap()
                .count(),
            0
        );
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    #[test]
    fn a_validated_copy_can_be_reused_only_when_it_still_matches() -> Result<()> {
        let directory = tempfile::tempdir().expect("private home");
        let folder = "tenkacloud-v3.2.0-linux-arm64";
        let mut program = [0u8; 120];
        program[32] = 64;
        program[54] = 56;
        program[56] = 1;
        program[64] = 1;
        program[..6].copy_from_slice(b"\x7fELF\x02\x01");
        program[18] = 183;
        let mut header = tar::Header::new_gnu();
        header.set_size(program.len() as u64);
        header.set_mode(0o755);
        let mut package = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        package
            .append_data(
                &mut header,
                format!("{folder}/tenkacloud"),
                program.as_slice(),
            )
            .expect("Linux release");
        let bytes = package.into_inner().expect("tar").finish().expect("gzip");
        let manifest = format!("{}  {folder}.tar.gz\n", sha256_hex(&bytes));
        for download in [true, false] {
            let (got, arch) = obtain(directory.path(), "v3.2.0", Some("arm64"), |url, _| {
                if url.ends_with("/SHA256SUMS") {
                    return Ok(manifest.as_bytes().to_owned());
                }
                assert!(download);
                assert_eq!(url, format!("{RELEASES}/v3.2.0/{folder}.tar.gz"));
                Ok(bytes.clone())
            })?;
            assert_eq!(arch, "arm64");
            assert_eq!(got, program);
        }
        assert!(
            obtain(directory.path(), "v3.2.0", Some("arm64"), |_, _| Ok(
                Vec::new()
            ))
            .is_err()
        );
        assert!(unpack(&bytes, folder, "x86_64").is_err());
        Ok(())
    }
}
