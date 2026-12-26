//! Resolving, verifying and locking the official Simulator release.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::{self, Permissions};
use std::future::pending;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use support::{fault, platform, run};
use tempfile::TempDir;
use tenkacloud_cloud::{Installer, Notice, Notify, ReleaseLimits};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_https::http::Received;
use tenkacloud_https::message::{Request, Response, Transport};
use tokio::sync::mpsc;

const REPOSITORY: &str = "https://github.com/susumutomita/TenkaCloudSimulator";
const API: &str = "https://api.github.com/repos/susumutomita/TenkaCloudSimulator/releases";
const ASSET: &str = "tenkacloud-simulator_linux_amd64";
const CDN: &str = "https://release-assets.githubusercontent.com/asset";

#[derive(Clone)]
struct Release {
    version: String,
    binary: Vec<u8>,
    build: String,
    sums: String,
}

fn sums(binary: &[u8], build: &str) -> String {
    let targets = ["linux_amd64", "linux_arm64", "darwin_amd64", "darwin_arm64"];
    let digest = sha256_hex(binary);
    let mut lines: Vec<String> = targets
        .iter()
        .map(|target| format!("{digest}  tenkacloud-simulator_{target}"))
        .collect();
    lines.push(format!("{}  BUILDINFO.json", sha256_hex(build)));
    lines.join("\n") + "\n"
}

impl Release {
    fn new(version: &str) -> Self {
        Self::built(version, |_| {})
    }
    fn built(version: &str, edit: impl FnOnce(&mut Value)) -> Self {
        let binary = format!("synthetic binary {version}, never executed").into_bytes();
        let mut build = json!({
            "version": version, "host_protocol": 1, "source_repository": REPOSITORY,
            "source_commit": "a".repeat(40),
        });
        edit(&mut build);
        let build = build.to_string();
        let sums = sums(&binary, &build);
        Self {
            version: version.into(),
            binary,
            build,
            sums,
        }
    }
    fn address(&self, name: &str) -> String {
        format!("{REPOSITORY}/releases/download/{}/{name}", self.version)
    }
}

type Answer = Rc<dyn Fn() -> Option<Response>>;

/// GitHub as published, with single addresses replaced. A `None` answer never arrives.
#[derive(Default)]
struct GitHub {
    releases: RefCell<Vec<Release>>,
    listed: RefCell<Option<Value>>,
    replaced: RefCell<HashMap<String, Answer>>,
    unreachable: Cell<bool>,
    calls: RefCell<Vec<Request>>,
}

impl GitHub {
    fn with(releases: &[Release]) -> Rc<Self> {
        let github = Self::default();
        *github.releases.borrow_mut() = releases.to_vec();
        Rc::new(github)
    }
    fn replace(&self, url: &str, answer: impl Fn() -> Option<Response> + 'static) {
        self.replaced
            .borrow_mut()
            .insert(url.to_owned(), Rc::new(answer));
    }
    fn status(&self, url: &str, status: u16) {
        self.replace(url, move || Some(Response::new(status, "private body")));
    }
    /// Fails one download at its gateway and publishes it through the API instead.
    fn gateway(&self, release: &Release, name: &str, status: u16) -> Value {
        self.status(&release.address(name), status);
        let content = match name {
            "SHA256SUMS" => release.sums.clone().into_bytes(),
            "BUILDINFO.json" => release.build.clone().into_bytes(),
            _ => release.binary.clone(),
        };
        self.replace(&format!("{API}/assets/123"), || {
            Some(Response::new(302, "").header("location", CDN))
        });
        self.replace(CDN, move || Some(Response::new(200, content.clone())));
        let metadata = json!({
            "tag_name": release.version, "draft": false, "prerelease": false,
            "assets": [{
                "id": 123, "name": name, "state": "uploaded",
                "url": format!("{API}/assets/123"),
                "browser_download_url": release.address(name),
            }],
        });
        self.describe(release, metadata.clone());
        metadata
    }
    fn describe(&self, release: &Release, metadata: Value) {
        let url = format!("{API}/tags/{}", release.version);
        self.replace(&url, move || Some(Response::new(200, metadata.to_string())));
    }
    fn urls(&self) -> Vec<String> {
        self.calls
            .take()
            .iter()
            .map(|call| call.url.to_string())
            .collect()
    }
    fn published(&self, url: &str) -> Response {
        let releases = self.releases.borrow();
        if url == format!("{API}?per_page=100") {
            let entry = |release: &Release| json!({ "tag_name": release.version, "draft": false, "prerelease": false });
            let list = self.listed.borrow().clone();
            let list = list.unwrap_or_else(|| releases.iter().map(entry).collect());
            return Response::new(200, list.to_string());
        }
        for release in releases.iter() {
            for (name, content) in [
                ("SHA256SUMS", &release.sums),
                ("BUILDINFO.json", &release.build),
            ] {
                if url == release.address(name) {
                    return Response::new(200, content.clone());
                }
            }
            if url.starts_with(&release.address("tenkacloud-simulator_")) {
                return Response::new(200, release.binary.clone());
            }
        }
        Response::new(404, "")
    }
}

#[async_trait(?Send)]
impl Transport for GitHub {
    async fn send(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method, "GET");
        assert!(request.header_value("authorization").is_none());
        let url = request.url.to_string();
        self.calls.borrow_mut().push(request);
        if self.unreachable.get() {
            return Err(Fault::internal("private-token"));
        }
        let answer = self.replaced.borrow().get(&url).cloned();
        match answer.map(|answer| answer()) {
            Some(Some(response)) => Ok(response),
            Some(None) => pending().await,
            None => Ok(self.published(&url)),
        }
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

struct Machine {
    github: Rc<GitHub>,
    limits: ReleaseLimits,
    target: (&'static str, &'static str),
    lines: Rc<RefCell<Vec<Notice>>>,
    cache: PathBuf,
    _directory: TempDir,
}

impl Machine {
    fn new(releases: &[Release]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), Permissions::from_mode(0o700)).unwrap();
        Self {
            github: GitHub::with(releases),
            limits: ReleaseLimits::default(),
            target: ("linux", "x86_64"),
            lines: Rc::default(),
            cache: fs::canonicalize(directory.path())
                .unwrap()
                .join("simulator-binaries"),
            _directory: directory,
        }
    }
    /// A machine that already runs `version` and now sees other releases.
    async fn locked(version: &str, releases: &[Release]) -> Self {
        let machine = Self::new(&[Release::new(version)]);
        machine.install(false).await.unwrap();
        *machine.github.releases.borrow_mut() = releases.to_vec();
        machine.github.calls.take();
        machine.lines.take();
        machine
    }
    async fn changing(
        &self,
        update: bool,
        replacing: impl FnOnce(&str) -> Result<()>,
    ) -> Result<PathBuf> {
        let lines = Rc::clone(&self.lines);
        let notify = Notify::new(move |line| lines.borrow_mut().push(line));
        let transport = Rc::clone(&self.github) as Rc<dyn Transport>;
        let mut installer = Installer::new(transport, platform(), notify);
        installer.limits = self.limits;
        installer.target = self.target;
        installer.install(&self.cache, update, replacing).await
    }
    async fn install(&self, update: bool) -> Result<PathBuf> {
        self.changing(update, |_| Ok(())).await
    }
    async fn refusal(&self, update: bool) -> String {
        fault(self.install(update).await)
    }
    fn lock_path(&self) -> PathBuf {
        self.cache.join("release-lock.json")
    }
    fn lock(&self) -> Value {
        serde_json::from_slice(&fs::read(self.lock_path()).unwrap()).unwrap()
    }
    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.cache).unwrap();
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
    fn said(&self) -> Vec<Notice> {
        self.lines.take()
    }
}

fn info(text: &str) -> Notice {
    Notice::Info(text.into())
}
fn warning(text: &str) -> Notice {
    Notice::Warning(text.into())
}

#[test]
fn a_first_start_locks_a_verified_release() {
    run(async {
        let machine = Machine::new(&[Release::new("v0.1.0")]);
        let binary = machine.install(false).await?;
        assert_eq!(fs::read(&binary).unwrap(), Release::new("v0.1.0").binary);
        assert_eq!(fs::metadata(&binary).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(machine.lock_path()).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(
            machine.files(),
            ["release-lock.json".into(), format!("v0.1.0-{ASSET}")]
        );
        let release = Release::new("v0.1.0");
        let digest = sha256_hex(&release.binary);
        // The exact file of the earlier host, so either can start from the other's lock.
        let expected = format!(
            "{{\n  \"schemaVersion\": 1,\n  \"hostProtocol\": 1,\n  \"version\": \"v0.1.0\",\n  \"buildInfoSha256\": \"{}\",\n  \"checksums\": {{\n    \"tenkacloud-simulator_linux_amd64\": \"{digest}\",\n    \"tenkacloud-simulator_linux_arm64\": \"{digest}\",\n    \"tenkacloud-simulator_darwin_amd64\": \"{digest}\",\n    \"tenkacloud-simulator_darwin_arm64\": \"{digest}\"\n  }}\n}}\n",
            sha256_hex(&release.build)
        );
        assert_eq!(fs::read_to_string(machine.lock_path()).unwrap(), expected);
        assert_eq!(
            machine.said(),
            [info("Simulator v0.1.0: verified local release lock.")]
        );

        // Another start checks again, but fetches and rewrites nothing.
        let before = fs::metadata(machine.lock_path()).unwrap();
        machine.github.calls.take();
        assert_eq!(machine.install(false).await?, binary);
        let after = fs::metadata(machine.lock_path()).unwrap();
        assert_eq!(
            (before.ino(), before.mtime_nsec()),
            (after.ino(), after.mtime_nsec())
        );
        assert!(!machine.github.urls().iter().any(|url| url.ends_with(ASSET)));
        assert_eq!(machine.said(), [info("Simulator v0.1.0: up to date.")]);
        Ok(())
    });
}

#[test]
fn every_supported_machine_shares_one_lock() {
    run(async {
        let mut machine = Machine::new(&[Release::new("v0.2.0")]);
        let targets = [
            (("linux", "x86_64"), "linux_amd64"),
            (("linux", "aarch64"), "linux_arm64"),
            (("macos", "x86_64"), "darwin_amd64"),
            (("macos", "aarch64"), "darwin_arm64"),
        ];
        for (target, asset) in targets {
            machine.target = target;
            let binary = machine.install(false).await?;
            let expected = format!("v0.2.0-tenkacloud-simulator_{asset}");
            assert_eq!(
                binary.file_name().unwrap().to_str(),
                Some(expected.as_str())
            );
        }
        machine.target = ("windows", "x86_64");
        assert!(machine.refusal(false).await.contains("support only"));
        Ok(())
    });
}

#[test]
fn the_newest_stable_compatible_release_is_chosen() {
    run(async {
        let incompatible = Release::built("v0.12.0", |build| build["host_protocol"] = 2.into());
        let older = Release::built("v0.11.0", |build| {
            build.as_object_mut().unwrap().remove("host_protocol");
        });
        let released = [
            Release::new("v0.9.0"),
            Release::new("v0.10.0"),
            incompatible,
            older,
        ];
        let machine = Machine::new(&released);
        let entry = |tag: &str, draft: bool, prerelease: bool| json!({ "tag_name": tag, "draft": draft, "prerelease": prerelease, "other": 1 });
        *machine.github.listed.borrow_mut() = Some(json!([
            entry("v9.0.0", true, false),
            entry("v8.0.0", false, true),
            entry("v7.0.0-rc.1", false, false),
            entry("../../escape", false, false),
            entry("v0.13.0", false, false),
            entry("v0.9.0", false, false),
            entry("v0.12.0", false, false),
            entry("v0.10.0", false, false),
            entry("v0.10.0", false, false),
            entry("v0.11.0", false, false),
        ]));
        machine.install(false).await?;
        assert_eq!(machine.lock()["version"], "v0.10.0");

        let none = Machine::new(&[]);
        assert!(
            none.refusal(false)
                .await
                .starts_with("No compatible official Simulator release")
        );
        *none.github.listed.borrow_mut() = Some(json!([{ "tag_name": 1 }]));
        assert!(none.refusal(false).await.contains("list is invalid"));
        *none.github.listed.borrow_mut() = Some(vec![entry("v1.0.0", false, false); 101].into());
        assert!(none.refusal(false).await.contains("list is invalid"));
        assert!(none.files().is_empty());
        Ok(())
    });
}

#[test]
fn tampered_or_ambiguous_metadata_publishes_nothing() {
    run(async {
        let good = Release::new("v0.2.0");
        let edited = |edit: fn(&mut Value)| Release::built("v0.2.0", edit);
        let sums = |edit: &dyn Fn(&str) -> String| {
            let sums = edit(&good.sums);
            Release {
                sums,
                ..good.clone()
            }
        };
        let first = good.sums.lines().next().unwrap().to_owned();
        let cases = [
            (
                sums(&|sums| format!("{sums}{first}\n")),
                "invalid or duplicated",
            ),
            (
                sums(&|sums| sums.replace("  ", " ")),
                "invalid or duplicated",
            ),
            (
                sums(&|sums| sums.replace("darwin_arm64", "other")),
                "supported assets",
            ),
            (
                sums(&|sums| format!("{sums}{}  extra\n", "0".repeat(64))),
                "supported assets",
            ),
            (
                Release {
                    build: good.build.clone() + " ",
                    ..good.clone()
                },
                "BUILDINFO checksum",
            ),
            (
                edited(|build| build["version"] = "v0.1.0".into()),
                "metadata is invalid",
            ),
            (
                edited(|build| build["source_commit"] = "invalid".into()),
                "metadata is invalid",
            ),
            (
                edited(|build| build["source_repository"] = "https://github.com/x/y".into()),
                "metadata is invalid",
            ),
            (
                Release {
                    binary: b"corrupt".to_vec(),
                    ..good.clone()
                },
                "checksum mismatch",
            ),
            (
                Release {
                    binary: Vec::new(),
                    ..good.clone()
                },
                "checksum mismatch",
            ),
        ];
        for (release, expected) in cases {
            let machine = Machine::new(std::slice::from_ref(&release));
            let refusal = machine.refusal(false).await;
            assert!(refusal.contains(expected), "{refusal}");
            assert!(machine.files().is_empty());
            // An existing installation is not replaced by what failed verification either.
            let machine = Machine::locked("v0.1.0", &[release]).await;
            let before = machine.files();
            assert!(machine.refusal(false).await.contains(expected));
            assert_eq!(machine.lock()["version"], "v0.1.0");
            assert_eq!(machine.files(), before);
            assert!(machine.said().is_empty());
        }
        Ok(())
    });
}

#[test]
fn a_newer_release_replaces_the_lock_after_its_state_was_saved() {
    run(async {
        for update in [false, true] {
            let machine = Machine::locked("v0.1.0", &[Release::new("v0.2.0")]).await;
            let refused = machine
                .changing(update, |_| Err(Fault::internal("no copy")))
                .await;
            assert_eq!(fault(refused), "no copy");
            assert_eq!(machine.lock()["version"], "v0.1.0");
            let replaced = Cell::new(String::new());
            let binary = machine.changing(update, |from| {
                assert_eq!(machine.lock()["version"], "v0.1.0");
                replaced.set(from.to_owned());
                Ok(())
            });
            assert_eq!(
                fs::read(binary.await?).unwrap(),
                Release::new("v0.2.0").binary
            );
            assert_eq!(replaced.take(), "v0.1.0");
            assert_eq!(machine.lock()["version"], "v0.2.0");
            assert_eq!(
                machine.said(),
                [info("Simulator updated from v0.1.0 to v0.2.0.")]
            );
            assert!(!machine.files().iter().any(|name| name.contains("lock-")));
        }
        Ok(())
    });
}

#[test]
fn a_locked_release_is_never_downgraded_or_silently_changed() {
    run(async {
        let machine = Machine::locked("v0.2.0", &[Release::new("v0.1.0")]).await;
        machine.install(false).await?;
        assert_eq!(
            machine.said(),
            [warning(
                "Simulator update check found v0.1.0, older than the locked v0.2.0 (a release may have been withdrawn); using v0.2.0."
            )]
        );
        assert!(machine.refusal(true).await.contains("would downgrade"));
        let changed = Release::built("v0.2.0", |build| build["extra"] = 1.into());
        let machine = Machine::locked("v0.2.0", &[changed]).await;
        for update in [false, true] {
            assert!(
                machine
                    .refusal(update)
                    .await
                    .contains("changed for the same version")
            );
        }
        Ok(())
    });
}

#[test]
fn an_unavailable_check_uses_the_lock_only_when_it_is_transient() {
    run(async {
        let list = format!("{API}?per_page=100");
        for status in [403, 429, 500, 503] {
            let machine = Machine::locked("v0.1.0", &[Release::new("v0.2.0")]).await;
            machine.github.status(&list, status);
            machine.install(false).await?;
            let said = format!("Simulator update check failed (HTTP {status}); using v0.1.0.");
            assert_eq!(machine.said(), [warning(&said)]);
            assert!(
                machine
                    .refusal(true)
                    .await
                    .contains(&format!("HTTP {status}"))
            );
        }
        for status in [400, 401, 404] {
            let machine = Machine::locked("v0.1.0", &[Release::new("v0.2.0")]).await;
            machine.github.status(&list, status);
            assert!(
                machine
                    .refusal(false)
                    .await
                    .contains(&format!("HTTP {status}"))
            );
        }
        let mut machine = Machine::locked("v0.1.0", &[Release::new("v0.2.0")]).await;
        machine.github.unreachable.set(true);
        machine.install(false).await?;
        let unreachable = "Simulator update check failed (GitHub is unreachable); using v0.1.0.";
        assert_eq!(machine.said(), [warning(unreachable)]);
        let refusal = machine.refusal(true).await;
        assert!(refusal.contains("check connectivity") && !refusal.contains("private-token"));

        // A lock gets the short limit; a strict update and a first start keep the long one.
        machine.github.unreachable.set(false);
        machine.github.replace(&list, || None);
        machine.limits.check = Duration::from_millis(20);
        machine.install(false).await?;
        let late = "Simulator update check failed (the check timed out); using v0.1.0.";
        assert_eq!(machine.said(), [warning(late)]);
        machine.limits = ReleaseLimits {
            resolve: Duration::from_millis(20),
            ..Default::default()
        };
        assert!(machine.refusal(true).await.contains("timed out"));
        assert!(!machine.files().contains(&".release-operation".to_owned()));
        let limits = ReleaseLimits::default();
        assert_eq!(
            (limits.resolve.as_secs(), limits.check.as_secs()),
            (120, 15)
        );

        let first = Machine::new(&[]);
        first.github.status(&list, 503);
        assert!(first.refusal(false).await.contains("HTTP 503"));
        assert!(first.files().is_empty());
        Ok(())
    });
}

#[test]
fn a_failed_gateway_is_replaced_once_by_the_exact_official_asset() {
    run(async {
        let release = Release::new("v0.2.0");
        for name in ["SHA256SUMS", "BUILDINFO.json", ASSET] {
            for status in [502, 503, 504] {
                let machine = Machine::new(std::slice::from_ref(&release));
                machine.github.gateway(&release, name, status);
                let binary = machine.install(false).await?;
                assert_eq!(fs::read(binary).unwrap(), release.binary);
                let calls = machine.github.calls.take();
                let asset = calls
                    .iter()
                    .filter(|call| call.url.path().ends_with("/assets/123"));
                let asset: Vec<_> = asset.collect();
                assert_eq!(asset.len(), 1);
                assert_eq!(
                    asset[0].header_value("accept"),
                    Some("application/octet-stream")
                );
            }
            for status in [400, 401, 403, 429, 500, 501] {
                let machine = Machine::new(std::slice::from_ref(&release));
                machine.github.gateway(&release, name, status);
                assert!(
                    machine
                        .refusal(false)
                        .await
                        .contains(&format!("HTTP {status}"))
                );
                assert!(
                    !machine
                        .github
                        .urls()
                        .iter()
                        .any(|url| url.contains("/tags/"))
                );
                assert!(machine.files().is_empty());
            }
            // A failed recovery neither repeats nor selects an older release.
            let older = Release::new("v0.1.0");
            for address in ["tags/v0.2.0", "assets/123"] {
                for status in [403, 404, 504] {
                    let releases = [older.clone(), release.clone()];
                    let machine = Machine::locked("v0.1.0", &releases).await;
                    machine.github.gateway(&release, name, 504);
                    let url = format!("{API}/{address}");
                    machine.github.status(&url, status);
                    let refusal = machine.refusal(true).await;
                    assert!(refusal.contains(&format!("HTTP {status}")), "{refusal}");
                    let calls = machine.github.urls();
                    assert_eq!(calls.iter().filter(|call| **call == url).count(), 1);
                    assert_eq!(machine.lock()["version"], "v0.1.0");
                }
            }
        }
        Ok(())
    });
}

#[test]
fn the_replacing_asset_must_be_the_one_published_for_the_release() {
    run(async {
        let release = Release::new("v0.2.0");
        let edits: [fn(&mut Value); 13] = [
            |info| info["tag_name"] = "v9.0.0".into(),
            |info| info["draft"] = true.into(),
            |info| info["prerelease"] = true.into(),
            |info| info["assets"] = json!([]),
            |info| {
                let asset = info["assets"][0].clone();
                info["assets"].as_array_mut().unwrap().push(asset);
            },
            |info| info["assets"][0]["name"] = "wrong".into(),
            |info| info["assets"][0]["state"] = "new".into(),
            |info| info["assets"][0]["id"] = (-1).into(),
            |info| info["assets"][0]["id"] = 1.5.into(),
            |info| info["assets"][0]["id"] = 9_007_199_254_740_992_u64.into(),
            |info| info["assets"][0]["url"] = "https://evil.example/assets/123".into(),
            |info| {
                let url = info["assets"][0]["browser_download_url"].as_str().unwrap();
                info["assets"][0]["browser_download_url"] = format!("{url}?spoof=1").into();
            },
            |info| *info = json!("not a release"),
        ];
        for name in ["BUILDINFO.json", ASSET] {
            for edit in edits {
                let machine = Machine::new(std::slice::from_ref(&release));
                let mut info = machine.github.gateway(&release, name, 504);
                edit(&mut info);
                machine.github.describe(&release, info);
                let refusal = machine.refusal(false).await;
                assert!(
                    refusal.starts_with("Simulator release asset API"),
                    "{refusal}"
                );
                assert!(
                    !machine
                        .github
                        .urls()
                        .iter()
                        .any(|url| url.contains("/assets/"))
                );
                assert!(machine.files().is_empty());
            }
        }
        Ok(())
    });
}

#[test]
fn downloads_stay_within_github_and_their_size() {
    run(async {
        let release = Release::new("v0.2.0");
        let moved = |location: &'static str| {
            move || Some(Response::new(302, "").header("location", location))
        };
        let machine = Machine::new(std::slice::from_ref(&release));
        let binary = release.binary.clone();
        machine.github.replace(&release.address(ASSET), moved(CDN));
        machine
            .github
            .replace(CDN, move || Some(Response::new(200, binary.clone())));
        machine.install(false).await?;
        let outside = [
            "https://attacker.example/binary",
            "http://github.com/asset",
            "https://user:secret@github.com/asset",
            "https://github.com:444/asset",
        ];
        for name in ["SHA256SUMS", ASSET] {
            for location in outside {
                let machine = Machine::new(std::slice::from_ref(&release));
                machine
                    .github
                    .replace(&release.address(name), moved(location));
                let refusal = machine.refusal(false).await;
                assert!(refusal.contains("outside the trusted GitHub"), "{refusal}");
                assert!(!refusal.contains("secret") && machine.files().is_empty());
            }
            let machine = Machine::new(std::slice::from_ref(&release));
            machine.github.replace(&release.address(name), moved(CDN));
            machine.github.replace(CDN, moved(CDN));
            assert!(machine.refusal(false).await.contains("redirect limit"));
            assert_eq!(
                machine
                    .github
                    .urls()
                    .iter()
                    .filter(|url| *url == CDN)
                    .count(),
                3
            );
        }
        let mut machine = Machine::new(std::slice::from_ref(&release));
        machine.limits.binary_bytes = 10;
        let size_limit = "exceeds the binary size limit";
        assert!(machine.refusal(false).await.contains(size_limit));
        machine.limits.binary_bytes = 100;
        machine.github.replace(&release.address(ASSET), || {
            Some(Response::new(200, "x").header("content-length", "999"))
        });
        assert!(machine.refusal(false).await.contains(size_limit));
        machine.github.replace(&release.address("SHA256SUMS"), || {
            Some(Response::new(200, " ".repeat(65_537)))
        });
        assert!(
            machine
                .refusal(false)
                .await
                .contains("metadata exceeds the size limit")
        );
        assert!(machine.files().is_empty());
        Ok(())
    });
}

/// A body whose rest never arrives, and one that breaks off.
fn stalled(start: &'static [u8], error: bool) -> Response {
    let (sender, body) = mpsc::channel(2);
    sender.try_send(Ok(start.to_vec().into())).unwrap();
    if error {
        sender
            .try_send(Err(Fault::internal("private-token")))
            .unwrap();
    } else {
        std::mem::forget(sender);
    }
    Response::live(200, Received(body))
}

#[test]
fn an_unfinished_download_leaves_no_file_behind() {
    run(async {
        let release = Release::new("v0.2.0");
        let mut machine = Machine::new(std::slice::from_ref(&release));
        machine.github.replace(&release.address(ASSET), || {
            Some(stalled(b"synthetic", true))
        });
        let refusal = machine.refusal(false).await;
        assert_eq!(
            refusal,
            "Simulator release download failed; check connectivity and cache permissions, then retry."
        );
        machine.limits.download = Duration::from_millis(20);
        machine.github.replace(&release.address(ASSET), || {
            Some(stalled(b"synthetic", false))
        });
        assert!(
            machine
                .refusal(false)
                .await
                .contains("cancelled or timed out")
        );
        assert!(machine.files().is_empty());

        // Cancelling drops the operation; a second one cannot start beside it.
        machine.limits = ReleaseLimits::default();
        let second = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(
                machine
                    .files()
                    .iter()
                    .any(|name| name.starts_with(".download-"))
            );
            machine.refusal(false).await
        };
        let active = tokio::select! {
            _ = machine.install(false) => panic!("the download never ends"),
            refusal = second => refusal,
        };
        assert!(active.contains("already active"), "{active}");
        assert!(machine.files().is_empty());
        Ok(())
    });
}

#[test]
fn an_unsafe_or_altered_cache_is_neither_used_nor_replaced() {
    run(async {
        let release = [Release::new("v0.1.0")];
        let machine = Machine::locked("v0.1.0", &release).await;
        let binary = machine.cache.join(format!("v0.1.0-{ASSET}"));
        fs::write(&binary, "corrupt").unwrap();
        assert!(
            machine
                .refusal(false)
                .await
                .contains("cache checksum mismatch")
        );
        assert_eq!(fs::read(&binary).unwrap(), b"corrupt");
        fs::remove_file(&binary).unwrap();
        // A missing executable is fetched again, verified against the retained lock.
        machine.install(false).await?;
        fs::set_permissions(&binary, Permissions::from_mode(0o755)).unwrap();
        assert!(
            machine
                .refusal(false)
                .await
                .contains("Unsafe simulator cache file")
        );
        fs::set_permissions(&binary, Permissions::from_mode(0o700)).unwrap();
        let other = machine.cache.join("other");
        fs::hard_link(&binary, &other).unwrap();
        assert!(
            machine
                .refusal(false)
                .await
                .contains("Unsafe simulator cache file")
        );
        fs::remove_file(&binary).unwrap();
        symlink(&other, &binary).unwrap();
        assert!(
            machine
                .refusal(false)
                .await
                .contains("Unsafe simulator cache file")
        );

        let lock = machine.lock_path();
        let original = fs::read_to_string(&lock).unwrap();
        let unsafe_lock = "Unsafe Simulator release lock";
        let kept = machine.cache.join("original.json");
        machine.github.calls.take();
        fs::set_permissions(&lock, Permissions::from_mode(0o644)).unwrap();
        assert!(machine.refusal(true).await.contains(unsafe_lock));
        fs::set_permissions(&lock, Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&lock, &kept).unwrap();
        assert!(machine.refusal(true).await.contains(unsafe_lock));
        fs::remove_file(&lock).unwrap();
        symlink(&kept, &lock).unwrap();
        assert!(machine.refusal(true).await.contains(unsafe_lock));
        fs::remove_file(&lock).unwrap();
        fs::rename(&kept, &lock).unwrap();
        for content in [
            "{}".to_owned(),
            original.replace("1,", "2,"),
            original.replace("v0.1", "v00.1"),
        ] {
            fs::write(&lock, &content).unwrap();
            assert!(machine.refusal(true).await.contains("lock is invalid"));
            assert_eq!(fs::read_to_string(&lock).unwrap(), content);
        }
        fs::write(&lock, " ".repeat(16_385)).unwrap();
        assert!(machine.refusal(true).await.contains(unsafe_lock));
        assert!(machine.github.urls().is_empty());

        // An insecure directory is not repaired, and a link is not entered.
        fs::set_permissions(&machine.cache, Permissions::from_mode(0o755)).unwrap();
        assert!(machine.refusal(false).await.contains("private directory"));
        assert_eq!(fs::metadata(&machine.cache).unwrap().mode() & 0o777, 0o755);
        let mut linked = Machine::new(&release);
        let target = linked.cache.with_file_name("target");
        fs::create_dir(&target).unwrap();
        symlink(&target, &linked.cache).unwrap();
        assert!(linked.refusal(false).await.contains("private directory"));
        linked.cache.push("nested");
        assert!(linked.refusal(false).await.contains("symlinks"));
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        Ok(())
    });
}
