//! The official native Simulator: resolved on GitHub, verified against its published checksums and
//! kept with a local lock. Nothing is built from source or replaced in place.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_files::{
    Insecure, create_new, lstat, open_read, owned, resolve, same_file, secure_directory,
};
use tokio::time::timeout;
use url::{Host, Url};

use super::sha256;
use crate::local::notice::Notify;
use crate::validate;
use tenkacloud_https::message::{Request, Response, Transport};

const REPOSITORY: &str = "https://github.com/susumutomita/TenkaCloudSimulator";
const RELEASE_API: &str = "https://api.github.com/repos/susumutomita/TenkaCloudSimulator/releases";
const DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 3;
const MAX_API_RESPONSE: usize = 2 * 1024 * 1024;
const MAX_METADATA: usize = 64 * 1024;
const MAX_LOCK: u64 = 16 * 1024;

/// Time and size limits, which only tests shorten.
#[derive(Debug, Clone, Copy)]
pub struct ReleaseLimits {
    /// A first start has no lock to fall back to, and a strict update must not.
    pub resolve: Duration,
    /// With a lock, an unreachable GitHub must not delay a start by minutes.
    pub check: Duration,
    pub download: Duration,
    pub binary_bytes: u64,
}

impl Default for ReleaseLimits {
    fn default() -> Self {
        Self {
            resolve: Duration::from_secs(120),
            check: Duration::from_secs(15),
            download: Duration::from_secs(120),
            binary_bytes: 256 * 1024 * 1024,
        }
    }
}

type Version = [u32; 3];

fn version(tag: &str) -> Option<Version> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        let number = r"(0|[1-9][0-9]{0,8})";
        pattern(&format!(r"\Av{number}\.{number}\.{number}\z"))
    });
    let parts = TAG.captures(tag)?;
    let number = |index: usize| parts[index].parse().ok();
    Some([number(1)?, number(2)?, number(3)?])
}

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants of this module"
)]
fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checksums {
    #[serde(rename = "tenkacloud-simulator_linux_amd64")]
    linux_amd64: String,
    #[serde(rename = "tenkacloud-simulator_linux_arm64")]
    linux_arm64: String,
    #[serde(rename = "tenkacloud-simulator_darwin_amd64")]
    darwin_amd64: String,
    #[serde(rename = "tenkacloud-simulator_darwin_arm64")]
    darwin_arm64: String,
}

/// `release-lock.json`: the one verified release this installation runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReleaseLock {
    schema_version: u32,
    host_protocol: u32,
    version: String,
    build_info_sha256: String,
    checksums: Checksums,
}

impl ReleaseLock {
    fn checked(self) -> Option<Self> {
        let sums = &self.checksums;
        let digests = [
            &self.build_info_sha256,
            &sums.linux_amd64,
            &sums.linux_arm64,
            &sums.darwin_amd64,
            &sums.darwin_arm64,
        ];
        let valid = self.schema_version == 1
            && self.host_protocol == 1
            && version(&self.version).is_some()
            && digests.iter().all(|digest| sha256(digest));
        valid.then_some(self)
    }

    /// The asset name and its checksum for this machine.
    fn asset(&self, os: &str, arch: &str) -> Result<(&'static str, &str)> {
        let sums = &self.checksums;
        Ok(match (os, arch) {
            ("linux", "x86_64") => ("tenkacloud-simulator_linux_amd64", &sums.linux_amd64),
            ("linux", "aarch64") => ("tenkacloud-simulator_linux_arm64", &sums.linux_arm64),
            ("macos", "x86_64") => ("tenkacloud-simulator_darwin_amd64", &sums.darwin_amd64),
            ("macos", "aarch64") => ("tenkacloud-simulator_darwin_arm64", &sums.darwin_arm64),
            _ => fail!(
                "Simulator release binaries support only Linux/macOS on x64/arm64. Supply an explicit simulator binary for this platform."
            ),
        })
    }
}

/// Why the newest release is unknown.
#[derive(Debug)]
enum Failure {
    /// GitHub could not answer. Nothing was verified or rejected.
    Unreachable,
    Http(u16),
    TimedOut,
    /// Fetched bytes or metadata failed verification, or nothing fits. Never replaced by the lock.
    Rejected(String),
}

impl Failure {
    /// Set when a locked release may start anyway.
    fn transient(&self) -> Option<String> {
        match self {
            Self::Unreachable => Some("GitHub is unreachable".to_owned()),
            Self::TimedOut => Some("the check timed out".to_owned()),
            Self::Http(status @ (403 | 429 | 500..=599)) => Some(format!("HTTP {status}")),
            Self::Http(_) | Self::Rejected(_) => None,
        }
    }
}

impl From<Failure> for Fault {
    fn from(failure: Failure) -> Self {
        Self::internal(match failure {
            Failure::Unreachable => "Simulator release resolution failed; check connectivity and GitHub availability. Existing locked bytes were not changed. Offline first use and explicit updates need network access.".to_owned(),
            Failure::TimedOut => "Simulator release resolution timed out; the existing lock was retained.".to_owned(),
            Failure::Http(status) => format!("Simulator release metadata unavailable (HTTP {status}); check connectivity or GitHub rate limits. The existing lock was retained."),
            Failure::Rejected(message) => message,
        })
    }
}

type Fetched<T> = std::result::Result<T, Failure>;

fn rejected<T>(message: &str) -> Fetched<T> {
    Err(Failure::Rejected(message.to_owned()))
}

fn invalid_json(_: serde_json::Error) -> Failure {
    Failure::Rejected("Simulator release metadata is invalid JSON; no lock was changed.".into())
}

#[derive(Deserialize)]
struct Listed {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    url: String,
    browser_download_url: String,
    state: String,
}

#[derive(Deserialize)]
struct Published {
    #[serde(flatten)]
    release: Listed,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct BuildInfo {
    version: String,
    #[serde(default)]
    host_protocol: Option<i64>,
    source_repository: String,
    source_commit: String,
}

/// Removes a directory or file that must not outlive the operation, however that ends.
struct Temporary(PathBuf, fn(&Path) -> std::io::Result<()>);

impl Drop for Temporary {
    fn drop(&mut self) {
        // A leftover is reported by the next operation; the first failure matters more.
        let _ = self.1(&self.0);
    }
}

pub struct Installer {
    pub transport: Rc<dyn Transport>,
    pub platform: Rc<dyn Platform>,
    pub notify: Notify,
    pub limits: ReleaseLimits,
    /// As `std::env::consts` names them.
    pub target: (&'static str, &'static str),
}

impl Installer {
    pub fn new(transport: Rc<dyn Transport>, platform: Rc<dyn Platform>, notify: Notify) -> Self {
        Self {
            transport,
            platform,
            notify,
            limits: ReleaseLimits::default(),
            target: (std::env::consts::OS, std::env::consts::ARCH),
        }
    }

    /// The verified executable to start. Every start looks for a newer release; only a strict
    /// `update` stops when GitHub cannot answer. `replacing` learns the old version before the
    /// lock moves on. Dropping the future cancels the operation and leaves the lock as it was.
    pub async fn install(
        &self,
        cache: &Path,
        update: bool,
        replacing: impl FnOnce(&str) -> Result<()>,
    ) -> Result<PathBuf> {
        let cache = resolve(cache)?;
        prepare(&cache)?;
        let mutex = cache.join(".release-operation");
        match DirBuilder::new().mode(0o700).create(&mutex) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => fail!(
                "Simulator release operation is already active. If a previous process was interrupted, confirm it has stopped before removing simulator-binaries/.release-operation and retrying."
            ),
            Err(_) => return Err(cache_unusable()),
        }
        let _operation = Temporary(mutex, |path| fs::remove_dir(path));

        let path = cache.join("release-lock.json");
        let current = read_lock(&path)?;
        let Some(current) = current else {
            let release = self.resolve(self.limits.resolve).await?;
            let binary = self.binary(&cache, &release).await?;
            self.write_lock(&path, &release, false)?;
            let version = release.version;
            self.notify
                .info(format!("Simulator {version}: verified local release lock."));
            return Ok(binary);
        };
        let Some(latest) = self.newer(&current, update).await? else {
            return self.binary(&cache, &current).await;
        };
        let binary = self.binary(&cache, &latest).await?;
        let (from, to) = (&current.version, &latest.version);
        if from == to {
            self.notify.info(format!("Simulator {to}: up to date."));
        } else {
            replacing(from)?;
            self.write_lock(&path, &latest, true)?;
            self.notify
                .info(format!("Simulator updated from {from} to {to}."));
        }
        Ok(binary)
    }

    /// The newest release, which may be the locked one. `None` keeps the lock without knowing
    /// that it is current, and has said why.
    async fn newer(&self, current: &ReleaseLock, update: bool) -> Result<Option<ReleaseLock>> {
        let locked = &current.version;
        let limit = if update {
            self.limits.resolve
        } else {
            self.limits.check
        };
        let latest = match self.resolve(limit).await {
            Ok(latest) => latest,
            Err(failure) => {
                let Some(reason) = failure.transient().filter(|_| !update) else {
                    return Err(failure.into());
                };
                self.notify.warn(format!(
                    "Simulator update check failed ({reason}); using {locked}."
                ));
                return Ok(None);
            }
        };
        if version(&latest.version) < version(locked) {
            if update {
                fail!(
                    "Simulator update would downgrade the locked release; the existing lock was retained."
                );
            }
            self.notify.warn(format!(
                "Simulator update check found {}, older than the locked {locked} (a release may have been withdrawn); using {locked}.",
                latest.version
            ));
            return Ok(None);
        }
        if latest.version == *locked && latest != *current {
            fail!(
                "Simulator release contents changed for the same version; the existing lock was retained. Use a new immutable release version."
            );
        }
        Ok(Some(latest))
    }

    async fn resolve(&self, limit: Duration) -> Fetched<ReleaseLock> {
        timeout(limit, self.newest())
            .await
            .unwrap_or(Err(Failure::TimedOut))
    }

    /// The newest stable release that speaks this host's protocol.
    async fn newest(&self) -> Fetched<ReleaseLock> {
        let list = self
            .fetch(&format!("{RELEASE_API}?per_page=100"), None)
            .await?;
        let list = text(list, MAX_API_RESPONSE).await?;
        let list: serde_json::Value = serde_json::from_str(&list).map_err(invalid_json)?;
        let list: Option<Vec<Listed>> = serde_json::from_value(list).ok();
        let Some(list) = list.filter(|list| list.len() <= 100) else {
            return rejected("Simulator release list is invalid; no lock was changed.");
        };
        let stable = list
            .into_iter()
            .filter(|release| !release.draft && !release.prerelease);
        let mut tags: Vec<(Version, String)> = stable
            .filter_map(|release| Some((version(&release.tag_name)?, release.tag_name)))
            .collect();
        tags.sort();
        tags.dedup();
        for (_, tag) in tags.iter().rev() {
            if let Some(release) = self.candidate(tag).await? {
                return Ok(release);
            }
        }
        rejected(
            "No compatible official Simulator release is published among the newest 100 releases. Retry after publication or use --simulator-binary / --no-simulator. No source build or AWS fallback was attempted.",
        )
    }

    /// `None` for a release without checksums or for another host protocol. Publisher checksums
    /// establish consistency, not independent protection against publisher compromise.
    async fn candidate(&self, tag: &str) -> Fetched<Option<ReleaseLock>> {
        let sums = self.metadata(tag, "SHA256SUMS", true).await?;
        let Some(sums) = sums.filter(|sums| !sums.is_empty()) else {
            return Ok(None);
        };
        let mut checksums = serde_json::Map::new();
        for line in sums.trim_end().split('\n') {
            let entry = line.split_once("  ").filter(|(digest, name)| {
                sha256(digest) && validate::made_of(name, 1..=usize::MAX, "._-")
            });
            let duplicated = entry
                .map(|(digest, name)| checksums.insert(name.to_owned(), digest.into()).is_some());
            if duplicated != Some(false) {
                return rejected("Simulator release checksum manifest is invalid or duplicated.");
            }
        }
        let build = self
            .metadata(tag, "BUILDINFO.json", false)
            .await?
            .unwrap_or_default();
        let digest = checksums.remove("BUILDINFO.json");
        if digest.as_ref().and_then(|digest| digest.as_str()) != Some(&sha256_hex(&build)) {
            return rejected("Simulator BUILDINFO checksum mismatch; release rejected.");
        }
        let info: serde_json::Value = serde_json::from_str(&build).map_err(invalid_json)?;
        let info: Option<BuildInfo> = serde_json::from_value(info).ok();
        let commit = |value: &str| {
            value.len() == 40
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let info = info.filter(|info| {
            info.version == tag
                && info.source_repository == REPOSITORY
                && commit(&info.source_commit)
        });
        let Some(info) = info else {
            return rejected("Simulator BUILDINFO metadata is invalid; release rejected.");
        };
        if info.host_protocol != Some(1) {
            return Ok(None);
        }
        let release = serde_json::from_value(checksums.into())
            .ok()
            .map(|checksums| ReleaseLock {
                schema_version: 1,
                host_protocol: 1,
                version: tag.to_owned(),
                build_info_sha256: sha256_hex(&build),
                checksums,
            });
        match release.and_then(ReleaseLock::checked) {
            Some(release) => Ok(Some(release)),
            None => {
                rejected("Simulator release checksum manifest does not match supported assets.")
            }
        }
    }

    /// A small published file; `None` only for a file that is `optional` and absent.
    async fn metadata(&self, tag: &str, name: &str, optional: bool) -> Fetched<Option<String>> {
        let (response, recovered) = self.download(tag, name).await?;
        // A missing API asset is a failed recovery, not permission to select an older release.
        if optional && !recovered && response.status == 404 {
            return Ok(None);
        }
        text(response, MAX_METADATA).await.map(Some)
    }

    /// One published file. A failing download gateway is replaced once by the official API.
    async fn download(&self, tag: &str, name: &str) -> Fetched<(Response, bool)> {
        let url = format!("{REPOSITORY}/releases/download/{tag}/{name}");
        let response = self.fetch(&url, None).await?;
        if !matches!(response.status, 502..=504) {
            return Ok((response, false));
        }
        drop(response);
        Ok((self.asset(tag, name, &url).await?, true))
    }

    /// Verifies the exact asset identity, then builds its API address from the verified ID. A
    /// supplied URL is never fetched.
    async fn asset(&self, tag: &str, name: &str, download: &str) -> Fetched<Response> {
        let release = self
            .fetch(&format!("{RELEASE_API}/tags/{tag}"), None)
            .await?;
        let release = text(release, MAX_API_RESPONSE).await?;
        let release: serde_json::Value = serde_json::from_str(&release).map_err(invalid_json)?;
        let release: Option<Published> = serde_json::from_value(release).ok();
        let release = release.filter(|Published { release, assets }| {
            let ids = 1..=9_007_199_254_740_991;
            let stable = !release.draft && !release.prerelease;
            stable && release.tag_name == tag && assets.iter().all(|asset| ids.contains(&asset.id))
        });
        let Some(release) = release else {
            return rejected(
                "Simulator release asset API metadata is invalid; the existing lock was retained.",
            );
        };
        let mut named = release.assets.iter().filter(|asset| asset.name == name);
        let official = named.next().filter(|asset| {
            asset.state == "uploaded"
                && asset.browser_download_url == download
                && asset.url == format!("{RELEASE_API}/assets/{}", asset.id)
        });
        let (Some(asset), None) = (official, named.next()) else {
            return rejected(
                "Simulator release asset API identity mismatch; the existing lock was retained.",
            );
        };
        let url = format!("{RELEASE_API}/assets/{}", asset.id);
        self.fetch(&url, Some("application/octet-stream")).await
    }

    /// Follows redirects only within GitHub's download hosts, without any credential.
    async fn fetch(&self, url: &str, accept: Option<&str>) -> Fetched<Response> {
        let mut url = Url::parse(url).map_err(|_| Failure::Unreachable)?;
        for _ in 0..=MAX_REDIRECTS {
            let mut request = Request::get(url.clone());
            if let Some(accept) = accept {
                request = request.header("accept", accept);
            }
            let sent = self.transport.send(request).await;
            let response = sent.map_err(|_| Failure::Unreachable)?;
            if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            let location = response.header_value("location");
            let Some(target) = location.and_then(|location| url.join(location).ok()) else {
                return rejected("Simulator release returned an invalid redirect.");
            };
            let trusted = target.scheme() == "https"
                && target.username().is_empty()
                && target.password().is_none()
                && target.port().is_none()
                && matches!(target.host(), Some(Host::Domain(host)) if DOWNLOAD_HOSTS.contains(&host));
            if !trusted {
                return rejected(
                    "Simulator release redirected outside the trusted GitHub download hosts.",
                );
            }
            url = target;
        }
        rejected("Simulator release exceeded the redirect limit.")
    }

    /// The cached executable, or a verified download of it.
    async fn binary(&self, cache: &Path, release: &ReleaseLock) -> Result<PathBuf> {
        let (os, arch) = self.target;
        let (asset, checksum) = release.asset(os, arch)?;
        let path = cache.join(format!("{}-{asset}", release.version));
        let limit = self.limits.binary_bytes;
        if verify_cached(&path, checksum, limit)? {
            return Ok(path);
        }
        let download = self.publish(&release.version, asset, checksum, &path);
        match timeout(self.limits.download, download).await {
            Ok(Ok(())) => Ok(path),
            Ok(Err(Some(fault))) => Err(fault),
            Ok(Err(None)) => fail!(
                "Simulator release download failed; check connectivity and cache permissions, then retry."
            ),
            Err(_) => fail!("Simulator download cancelled or timed out; retry when ready."),
        }
    }

    /// `Err(None)` is a cause that may carry private details of this machine or its network.
    async fn publish(
        &self,
        tag: &str,
        asset: &str,
        checksum: &str,
        path: &Path,
    ) -> std::result::Result<(), Option<Fault>> {
        let limit = self.limits.binary_bytes;
        let refused = |message: String| Some(Fault::internal(message));
        let downloaded = self.download(tag, asset).await;
        let (mut response, _) = downloaded.map_err(|failure| match failure {
            Failure::Unreachable | Failure::TimedOut => None,
            Failure::Http(_) | Failure::Rejected(_) => Some(failure.into()),
        })?;
        if !response.ok() {
            return Err(refused(format!(
                "Simulator release binary unavailable (HTTP {}); check connectivity and GitHub availability, then retry or supply --simulator-binary. Existing locked bytes were not changed.",
                response.status
            )));
        }
        let oversized = || refused("Simulator release exceeds the binary size limit.".into());
        let declared = response.header_value("content-length");
        if declared.is_some_and(|size| !size.parse().is_ok_and(|size: u64| size <= limit)) {
            return Err(oversized());
        }
        let hidden = |_: std::io::Error| None;
        let temporary = path.with_file_name(format!(".download-{}", random_token(&*self.platform)));
        let mut file = create_new(&temporary).map_err(hidden)?;
        let temporary = Temporary(temporary, |path| fs::remove_file(path));
        let mut hash = Sha256::new();
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| None)? {
            size += chunk.len() as u64;
            if size > limit {
                return Err(oversized());
            }
            hash.update(&chunk);
            file.write_all(&chunk).map_err(hidden)?;
        }
        if size == 0 || hex(hash) != checksum {
            return Err(refused(
                "Simulator release checksum mismatch; download discarded.".into(),
            ));
        }
        file.sync_all().map_err(hidden)?;
        file.set_permissions(Permissions::from_mode(0o700))
            .map_err(hidden)?;
        drop(file);
        // A link publishes atomically and never replaces an existing executable.
        match fs::hard_link(&temporary.0, path) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(None),
            _ => drop(temporary),
        }
        let verified = verify_cached(path, checksum, limit).map_err(Some)?;
        verified.then_some(()).ok_or(None)
    }

    fn write_lock(&self, path: &Path, release: &ReleaseLock, replace: bool) -> Result<()> {
        let unusable = |_: std::io::Error| cache_unusable();
        let name = format!("release-lock.json.lock-{}", random_token(&*self.platform));
        let temporary = path.with_file_name(name);
        let mut file = create_new(&temporary).map_err(unusable)?;
        let content = format!("{}\n", serde_json::to_string_pretty(release)?);
        let written = file
            .write_all(content.as_bytes())
            .and_then(|()| file.sync_all());
        let published = written.and_then(|()| {
            if replace {
                fs::rename(&temporary, path)
            } else {
                fs::hard_link(&temporary, path)
            }
        });
        if replace && published.is_ok() {
            return Ok(());
        }
        // A published lock must keep a single name; an unpublished one must not remain.
        let removed = fs::remove_file(&temporary);
        published.and(removed).map_err(unusable)
    }
}

fn hex(hash: Sha256) -> String {
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cache_unusable() -> Fault {
    Fault::internal(
        "The Simulator release cache could not be written; check the permissions of the simulator-binaries directory.",
    )
}

fn prepare(cache: &Path) -> Result<()> {
    secure_directory(cache).map_err(|reason| match reason {
        Insecure::Linked => Fault::internal(
            "Simulator cache path must not contain symlinks or non-directories.",
        ),
        Insecure::Replaceable => {
            Fault::internal("Simulator cache path contains an unsafe writable directory.")
        }
        Insecure::Shared => Fault::internal(
            "Simulator cache must be a private directory owned by the current user (mode 0700), without symlinks.",
        ),
        Insecure::Other => cache_unusable(),
    })
}

/// A bounded text answer of GitHub.
async fn text(mut response: Response, limit: usize) -> Fetched<String> {
    if !response.ok() {
        return Err(Failure::Http(response.status));
    }
    let mut content = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Unreachable)? {
        if content.len() + chunk.len() > limit {
            return rejected("Simulator release metadata exceeds the size limit.");
        }
        content.extend_from_slice(&chunk);
    }
    match String::from_utf8(content) {
        Ok(content) => Ok(content),
        Err(_) => rejected("Simulator release metadata is not UTF-8 text; no lock was changed."),
    }
}

fn read_lock(path: &Path) -> Result<Option<ReleaseLock>> {
    let Some(stat) = lstat(path)? else {
        return Ok(None);
    };
    let safe = stat.is_file()
        && stat.nlink() == 1
        && owned(&stat)
        && stat.mode() & 0o7777 == 0o600
        && stat.len() <= MAX_LOCK;
    if !safe {
        fail!(
            "Unsafe Simulator release lock: use an owner-only regular file without links; it will not be overwritten."
        );
    }
    let read = || {
        let file = open_read(path).ok()?;
        let mut content = Vec::new();
        same_file(&stat, &file).ok().filter(|same| *same)?;
        file.take(MAX_LOCK + 1).read_to_end(&mut content).ok()?;
        let lock: ReleaseLock = serde_json::from_slice(&content).ok()?;
        lock.checked().filter(|_| content.len() as u64 <= MAX_LOCK)
    };
    match read() {
        Some(lock) => Ok(Some(lock)),
        None => fail!("Simulator release lock is invalid; it was not changed."),
    }
}

/// Whether the executable is present. A present one that is unsafe or altered is an error: it is
/// neither executed nor replaced.
fn verify_cached(path: &Path, checksum: &str, limit: u64) -> Result<bool> {
    let Some(stat) = lstat(path)? else {
        return Ok(false);
    };
    let safe = stat.is_file()
        && stat.nlink() == 1
        && owned(&stat)
        && stat.mode() & 0o7777 == 0o700
        && stat.len() <= limit;
    if !safe {
        fail!(
            "Unsafe simulator cache file. Remove it manually and retry; it will not be executed or replaced."
        );
    }
    let changed =
        |_: std::io::Error| Fault::internal("Simulator cache changed during verification.");
    let mut file = open_read(path).map_err(changed)?;
    if !same_file(&stat, &file).map_err(changed)? {
        fail!("Simulator cache changed during verification.");
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(changed)?;
    if hex(hash) != checksum {
        fail!(
            "Simulator cache checksum mismatch. Remove the cached binary manually and retry; it will not be executed."
        );
    }
    Ok(true)
}
