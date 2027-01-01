//! TenkaCloudSimulator, which the executable carries: one official release, pinned by digest.
//!
//! Its repository is <https://github.com/susumutomita/TenkaCloudSimulator>. `simulator.json` names
//! the release, and only `make simulator-update` moves it to another one.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tenkacloud_core::js;

use crate::Built;
use crate::notices::Component;
use crate::parts::fetch;

const RELEASES: &str = "https://github.com/susumutomita/TenkaCloudSimulator/releases";
const NEWEST: &str =
    "https://api.github.com/repos/susumutomita/TenkaCloudSimulator/releases/latest";
const PIN: &str = "simulator.json";
const COPYRIGHT: &str = "Copyright (c) 2024 bull";
/// How this repository starts the Simulator and asks it.
const HOST_PROTOCOL: u64 = 1;
const PLATFORMS: [&str; 4] = ["darwin_amd64", "darwin_arm64", "linux_amd64", "linux_arm64"];

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    version: String,
    commit: String,
    /// The digest of the executable for each platform.
    sha256: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    rust_sha256: BTreeMap<String, String>,
}

impl Pin {
    fn read(root: &Path) -> Built<Self> {
        Ok(serde_json::from_slice(&fs::read(root.join(PIN))?)?)
    }
}

fn asset(version: &str, name: &str) -> String {
    format!("{RELEASES}/download/{version}/{name}")
}

/// The platform that is built for, as a release of the Simulator names it.
fn platform() -> Built<String> {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        other => return Err(format!("The Simulator does not run on {other}.").into()),
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => return Err(format!("The Simulator does not run on {other}.").into()),
    };
    Ok(format!("{system}_{processor}"))
}

/// Writes nothing that is not the expected executable.
fn pack(executable: &[u8], version: &str, expected: &str, directory: &Path) -> Built<()> {
    if js::sha256_hex(executable) != expected {
        return Err(format!("The Simulator {version} is not what {PIN} expects.").into());
    }
    fs::create_dir_all(directory)?;
    let mut work = tempfile::NamedTempFile::new_in(directory)?;
    let mut encoder = GzEncoder::new(&mut work, Compression::best());
    encoder.write_all(executable)?;
    encoder.finish()?;
    work.persist(directory.join("simulator.gz"))?;
    // Written last: a directory that names a release has it.
    let release = json!({ "version": version, "sha256": expected });
    fs::write(directory.join("release.json"), release.to_string())?;
    Ok(())
}

/// Puts the pinned release for this machine into `directory`, for the executable to be built.
pub fn provide(root: &Path, directory: &Path) -> Built<PathBuf> {
    let (pin, platform) = (Pin::read(root)?, platform()?);
    if !pin.rust_sha256.is_empty() {
        if !PLATFORMS.iter().eq(pin.rust_sha256.keys()) {
            return Err("Incomplete Rust Simulator pin".into());
        }
        provide_one(
            &pin.version,
            &format!("tenkacloud-simulator-rust_{platform}"),
            &pin.rust_sha256[&platform],
            &directory.join("rust"),
        )?;
    }
    let expected = pin.sha256.get(&platform);
    let expected = expected.ok_or_else(|| format!("{PIN} names no digest for {platform}."))?;
    provide_one(
        &pin.version,
        &format!("tenkacloud-simulator_{platform}"),
        expected,
        directory,
    )?;
    // The Go-only pin must not pick up a Rust executable from an earlier build.
    let release = json!({"version":pin.version,"sha256":expected,"rustSha256":pin.rust_sha256.get(&platform)});
    fs::write(directory.join("release.json"), release.to_string())?;
    Ok(directory.to_owned())
}

fn provide_one(version: &str, name: &str, expected: &str, directory: &Path) -> Built<()> {
    let there = fs::read(directory.join("release.json")).ok();
    let there = there.and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok());
    if there.is_some_and(|there| there["sha256"] == expected && there["version"] == version)
        && directory.join("simulator.gz").is_file()
    {
        let mut bytes = Vec::new();
        let file = fs::File::open(directory.join("simulator.gz"))?;
        flate2::read::GzDecoder::new(file).read_to_end(&mut bytes)?;
        if js::sha256_hex(&bytes) != expected {
            return Err(format!("The cached {name} does not match {PIN}.").into());
        }
        return Ok(());
    }
    eprintln!("Downloading {name} {version}...");
    let executable = fetch(&asset(version, name))?;
    pack(&executable, version, expected, directory)
}

/// What a pack says about the pinned release, whose own license the `permission` of MIT is.
pub fn component(root: &Path, permission: &str) -> Built<Component> {
    let pin = Pin::read(root)?;
    let origin = format!(
        "https://github.com/susumutomita/TenkaCloudSimulator/tree/{}",
        pin.commit
    );
    let text = format!(
        "{COPYRIGHT}\n\n{}\n\nIts source is {origin}\nThe licenses of what it contains are part of it. To read them, start it with\n\"tenkacloud simulator\", sign in at /_simulator/console/ and open /_simulator/licenses/.",
        permission.trim()
    );
    Ok(Component {
        name: format!("TenkaCloudSimulator {}", pin.version),
        license: "MIT".to_owned(),
        origin,
        texts: vec![text],
    })
}

/// What a release says about itself: which executables it has, and what they were built from.
fn pin(version: &str, checksums: &str, build: &[u8]) -> Built<Pin> {
    #[derive(Deserialize)]
    struct Build {
        version: String,
        source_commit: String,
        host_protocol: u64,
    }
    let digests: BTreeMap<&str, &str> = checksums
        .lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(digest, name)| (name, digest))
        .collect();
    let digest = |name: &str| {
        let digest = digests.get(name).copied();
        digest.ok_or_else(|| format!("The Simulator {version} has no checksum of {name}."))
    };
    if js::sha256_hex(build) != digest("BUILDINFO.json")? {
        return Err(format!("BUILDINFO.json of {version} is not what was published.").into());
    }
    let build: Build = serde_json::from_slice(build)?;
    if build.version != version || build.host_protocol != HOST_PROTOCOL {
        return Err(format!("This repository cannot start the Simulator {version}.").into());
    }
    let sha256 = PLATFORMS.map(|platform| {
        let digest = digest(&format!("tenkacloud-simulator_{platform}"))?;
        Ok((platform.to_owned(), digest.to_owned()))
    });
    let mut rust_sha256 = BTreeMap::new();
    if digests
        .keys()
        .any(|name| name.starts_with("tenkacloud-simulator-rust_"))
    {
        for platform in PLATFORMS {
            let hash = digest(&format!("tenkacloud-simulator-rust_{platform}"))?;
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("Invalid Rust Simulator digest".into());
            }
            rust_sha256.insert(platform.to_owned(), hash.to_owned());
        }
    }
    Ok(Pin {
        rust_sha256,
        version: version.to_owned(),
        commit: build.source_commit,
        sha256: sha256.into_iter().collect::<Built<_>>()?,
    })
}

/// Names the newest release in `simulator.json`. A person reviews that change like any other.
pub fn update(root: &Path) -> Built<String> {
    #[derive(Deserialize)]
    struct Newest {
        tag_name: String,
    }
    let Newest { tag_name: version } = serde_json::from_slice(&fetch(NEWEST)?)?;
    let checksums = String::from_utf8(fetch(&asset(&version, "SHA256SUMS"))?)?;
    let build = fetch(&asset(&version, "BUILDINFO.json"))?;
    let newest = pin(&version, &checksums, &build)?;
    if newest != Pin::read(root)? {
        let text = serde_json::to_string_pretty(&newest)?;
        fs::write(root.join(PIN), format!("{text}\n"))?;
    }
    Ok(version)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;
    use std::io::Read;

    use flate2::read::GzDecoder;
    use tenkacloud_core::js::sha256_hex;

    use super::{PLATFORMS, Pin, pack, pin, platform};

    #[test]
    fn only_the_pinned_executable_is_carried() {
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("simulator");
        let expected = sha256_hex(b"simulator");
        let refused = pack(b"another", "v1.2.3", &expected, &directory).unwrap_err();
        assert!(refused.to_string().contains("not what simulator.json"));
        assert!(!directory.exists());
        pack(b"simulator", "v1.2.3", &expected, &directory).unwrap();
        let mut text = String::new();
        let packed = fs::File::open(directory.join("simulator.gz")).unwrap();
        GzDecoder::new(packed).read_to_string(&mut text).unwrap();
        assert_eq!(text, "simulator");
        let release = fs::read_to_string(directory.join("release.json")).unwrap();
        assert!(release.contains("v1.2.3") && release.contains(&expected));
    }

    #[test]
    fn both_pins_are_checked_and_a_go_only_pin_ignores_an_earlier_rust_cache() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path();
        let directory = root.join("simulator");
        let rust = directory.join("rust");
        let version = "v1.2.3";
        let go_hash = sha256_hex(b"go fixture");
        let rust_hash = sha256_hex(b"rust fixture");
        pack(b"go fixture", version, &go_hash, &directory).unwrap();
        pack(b"rust fixture", version, &rust_hash, &rust).unwrap();
        let hashes = |digest: &str| {
            PLATFORMS
                .map(|platform| (platform.to_owned(), digest.to_owned()))
                .into_iter()
                .collect()
        };
        let mut pin = Pin {
            version: version.to_owned(),
            commit: "fixture".into(),
            sha256: hashes(&go_hash),
            rust_sha256: hashes(&rust_hash),
        };
        let write =
            |pin: &Pin| fs::write(root.join(super::PIN), serde_json::to_vec(pin).unwrap()).unwrap();
        let read = || {
            serde_json::from_slice::<serde_json::Value>(
                &fs::read(directory.join("release.json")).unwrap(),
            )
            .unwrap()
        };
        write(&pin);
        super::provide(root, &directory).unwrap();
        assert_eq!(read()["sha256"], go_hash);
        assert_eq!(read()["rustSha256"], rust_hash);
        fs::copy(directory.join("simulator.gz"), rust.join("simulator.gz")).unwrap();
        assert!(super::provide(root, &directory).is_err());
        pin.rust_sha256.clear();
        write(&pin);
        super::provide(root, &directory).unwrap();
        assert!(read()["rustSha256"].is_null());
    }

    #[test]
    fn this_repository_names_a_whole_release() {
        let pin = Pin::read(&crate::root().unwrap()).unwrap();
        assert!(PLATFORMS.iter().eq(pin.sha256.keys()));
        assert!(pin.sha256.contains_key(&platform().unwrap()));
        assert_eq!(pin.commit.len(), 40);
        assert!(pin.sha256.values().all(|digest| digest.len() == 64));
    }

    #[test]
    fn a_release_is_pinned_only_if_the_host_can_start_it() {
        let build = |version: &str, protocol: u64| {
            format!(
                r#"{{"version":"{version}","source_commit":"c0","host_protocol":{protocol},"cgo_enabled":false}}"#
            )
        };
        let checksums = |build: &str| {
            let names = PLATFORMS.map(|platform| format!("d1  tenkacloud-simulator_{platform}\n"));
            format!("{}  BUILDINFO.json\n{}", sha256_hex(build), names.concat())
        };
        let published = build("v1.2.3", 1);
        let mut both = checksums(&published);
        for platform in PLATFORMS {
            both.push_str(&format!(
                "{}  tenkacloud-simulator-rust_{platform}\n",
                sha256_hex(platform)
            ));
            if platform != "linux_arm64" {
                assert!(pin("v1.2.3", &both, published.as_bytes()).is_err());
            }
        }
        let dual = pin("v1.2.3", &both, published.as_bytes()).unwrap();
        for platform in PLATFORMS {
            assert_eq!(dual.rust_sha256[platform], sha256_hex(platform));
            assert_eq!(dual.sha256[platform], "d1");
        }
        let named = |build: &str| pin("v1.2.3", &checksums(build), build.as_bytes());
        let pinned = named(&build("v1.2.3", 1)).unwrap();
        assert_eq!((&*pinned.version, &*pinned.commit), ("v1.2.3", "c0"));
        assert_eq!(pinned.sha256["linux_arm64"], "d1");
        for other in [build("v1.2.4", 1), build("v1.2.3", 2)] {
            assert!(named(&other).is_err(), "{other}");
        }
        let (published, changed) = (build("v1.2.3", 1), build("v1.2.3", 1) + " ");
        assert!(pin("v1.2.3", &checksums(&published), changed.as_bytes()).is_err());
        let without = checksums(&published).replace("linux_arm64", "plan9");
        assert!(pin("v1.2.3", &without, published.as_bytes()).is_err());
    }
}
