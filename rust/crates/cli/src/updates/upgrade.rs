//! A previous tap result may offer an upgrade, never authorize one.

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::model::scoring_ended;
use tenkacloud_files::{create_new, read_private, secure_directory};
use tenkacloud_sqlite::LocalDatabase;

use super::{FORMULA, Notice, in_homebrew, platform, version};
use crate::local::{ControllerLock, assert_host_database};
use crate::output::warn;

const BREW_FORMULA: &str = "susumutomita/tap/tenkacloud";
const CACHE: &str = "update-check.json";
const RESTART: &str = "TENKACLOUD_AFTER_UPGRADE";

#[derive(Deserialize, Serialize)]
struct Checked {
    source: String,
    platform: String,
    installed: String,
    available: String,
    at: u64,
}

fn now() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

impl Checked {
    fn offers(&self, current: &str, target: &str, time: u64) -> Option<&str> {
        (self.source == FORMULA
            && self.platform == target
            && self.installed == current
            && self.at <= time
            && version(&self.available)? > version(current)?)
        .then_some(self.available.as_str())
    }
}

/// The host owns the private directory. Replace even a negative or failed result
/// so a former offer cannot outlive a more recent check.
pub(super) fn remember(data: &Path, target: &str, notice: Option<&Notice>) -> Option<()> {
    let checked = match notice {
        Some(update) => Some(Checked {
            source: FORMULA.to_owned(),
            platform: target.to_owned(),
            installed: update.installed.clone(),
            available: update.available.clone(),
            at: now()?,
        }),
        None => None,
    };
    let path = data.join(CACHE);
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = create_new(&temporary).ok()?;
    let result = serde_json::to_writer(&mut file, &checked).is_ok()
        && file.sync_all().is_ok()
        && fs::rename(&temporary, path).is_ok();
    if !result {
        let _ = fs::remove_file(temporary);
    }
    result.then_some(())
}

fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && env::var_os("CI").is_none()
        && env::var_os("GITHUB_ACTIONS").is_none()
}

/// Resolve both commands from the running installation, not PATH or the cache.
fn official(prefix: &Path) -> Option<PathBuf> {
    let exe = prefix.join("bin/tenkacloud").canonicalize().ok()?;
    let cellar = prefix.join("Cellar/tenkacloud");
    if !in_homebrew(&exe)? || exe.ancestors().nth(3)? != cellar {
        return None;
    }
    let receipt = exe.ancestors().nth(2)?.join("INSTALL_RECEIPT.json");
    let receipt: serde_json::Value = serde_json::from_slice(&fs::read(receipt).ok()?).ok()?;
    (receipt["source"]["tap"] == "susumutomita/tap").then_some(exe)
}

fn idle(data: &Path) -> Option<ControllerLock> {
    let lock = ControllerLock::acquire(data).ok()?;
    let path = data.join("hosting.sqlite");
    assert_host_database(&path).ok()?;
    let db = LocalDatabase::open_read_only(&path).ok()?;
    let rows = db.query("SELECT body FROM host_events", &[]).ok()?;
    db.close().ok()?;
    for row in rows {
        let event = serde_json::from_str(text(&row, 0).ok()?).ok()?;
        if !scoring_ended(&event) {
            return None;
        }
    }
    Some(lock)
}

fn consent(current: &str, next: &str) -> bool {
    let mut answer = String::new();
    let mut term = io::stdout().lock();
    if write!(term, "TenkaCloud {current} → {next}. Run brew update && brew upgrade {BREW_FORMULA} and restart? [y/N] ").is_err()
        || term.flush().is_err() || io::stdin().read_line(&mut answer).is_err()
    {
        return false;
    }
    answer.ends_with('\n')
        && matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "はい"
        )
}

fn installed_release(output: &[u8], next: &str) -> Option<[u64; 3]> {
    let line = std::str::from_utf8(output)
        .ok()?
        .strip_prefix("tenkacloud ")?;
    let installed = version(line.split_once(',')?.0)?;
    (installed >= version(next)?).then_some(installed)
}

fn run(prefix: &Path, brew: &Path, old: &Path, next: &str) -> &'static str {
    for args in [&["update"][..], &["upgrade", BREW_FORMULA]] {
        if !Command::new(brew)
            .args(args)
            .status()
            .is_ok_and(|status| status.success())
        {
            return "Homebrew did not finish";
        }
    }
    let Some(new) = official(prefix).filter(|exe| exe != old) else {
        return "the new Homebrew executable could not be verified";
    };
    let verified = Command::new(&new)
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| installed_release(&output.stdout, next))
        .is_some();
    if !verified {
        return "the installed version could not be verified or is older than the offer";
    }
    let _error = Command::new(new)
        .args(env::args_os().skip(1))
        .env(RESTART, "1")
        .exec();
    "the new executable could not start"
}

pub(crate) fn offer(data: &Path, current: &str) -> Option<()> {
    if env::var_os(RESTART).is_some() || !interactive() {
        return None;
    }
    let exe = env::current_exe().ok()?.canonicalize().ok()?;
    if !in_homebrew(&exe)? {
        return None;
    }
    let prefix = exe.ancestors().nth(5)?;
    if official(prefix)? != exe {
        return None;
    }
    // Validate the target, but let Homebrew infer its prefix from the original path.
    let brew = prefix.join("bin/brew");
    let target = brew.canonicalize().ok()?;
    if target != brew && target != prefix.join("Homebrew/bin/brew") {
        return None;
    }
    let data = tenkacloud_files::resolve(data).ok()?;
    if !data.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let data = data.canonicalize().ok()?;
    secure_directory(&data).ok()?;
    let checked: Checked =
        serde_json::from_slice(&read_private(&data.join(CACHE), 4096).ok()?).ok()?;
    let next = checked.offers(current, platform()?, now()?)?;
    let _ownership = idle(&data)?;
    // Another launch may have refreshed the offer while we were opening the lock.
    let fresh: Checked =
        serde_json::from_slice(&read_private(&data.join(CACHE), 4096).ok()?).ok()?;
    if fresh.offers(current, platform()?, now()?)? != next {
        return None;
    }
    if consent(current, next) {
        let reason = run(prefix, &brew, &exe, next);
        warn(format_args!(
            "Update failed: {reason}. Continuing with {current}."
        ));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_idle_host_can_offer_an_upgrade() {
        let root = tempfile::tempdir().expect("directory");
        let data = root.path();
        assert!(idle(data).is_none());
        let path = data.join("hosting.sqlite");
        tenkacloud_files::prepare_database(&path).expect("private db");
        let db = LocalDatabase::open(&path).expect("open");
        db.exec(
            "CREATE TABLE host_schema(version INTEGER);
            INSERT INTO host_schema VALUES(5);
            CREATE TABLE host_events(body TEXT);",
        )
        .expect("schema");
        assert!(idle(data).is_some());
        let lock = ControllerLock::acquire(data).expect("exclusive");
        assert!(idle(data).is_none());
        drop(lock);
        for state in [
            "DRAFT",
            "DEPLOYING",
            "READY",
            "UNKNOWN",
            "ENDED",
            "TEARDOWN",
            "ARCHIVED",
        ] {
            let event = serde_json::json!({
                "eventId":"event", "name":"Sample", "status":state, "createdAt":"2026-01-01T00:00:00Z",
                "updatedAt":"2026-01-01T00:00:00Z", "expiresAt":2100000000, "scoringLocked":false,
                "scoreboardFreezeMinutes":0, "problems":[]
            });
            db.exec(&format!(
                "DELETE FROM host_events; INSERT INTO host_events VALUES('{event}');"
            ))
            .expect("event");
            assert_eq!(
                idle(data).is_some(),
                matches!(state, "ENDED" | "TEARDOWN" | "ARCHIVED")
            );
        }
        db.exec("UPDATE host_events SET body='malformed'")
            .expect("invalid");
        assert!(idle(data).is_none());
    }

    #[test]
    fn a_newer_release_is_also_an_upgrade() {
        for (installed, valid) in [
            ("v3.2.0", true),
            ("v3.10.0", true),
            ("v3.1.9", false),
            ("v3.2.1-rc1", false),
        ] {
            let line = format!("tenkacloud {installed}, for problem packs");
            assert_eq!(
                installed_release(line.as_bytes(), "v3.2.0").is_some(),
                valid
            );
        }
    }

    #[test]
    fn a_matching_offer_does_not_expire() {
        let mut result = Checked {
            source: FORMULA.into(),
            platform: "linux-x64".into(),
            installed: "v3.2.0".into(),
            available: "v3.10.0".into(),
            at: 100,
        };
        let check = |r: &Checked| r.offers("v3.2.0", "linux-x64", 101).is_some();
        assert!(check(&result));
        assert!(result.offers("v3.2.0", "linux-x64", 99).is_none());
        assert!(result.offers("v3.2.0", "linux-x64", 86501).is_some());
        assert!(result.offers("v3.2.0", "macos-arm64", 101).is_none());
        for tag in ["v3.2.0", "v3.1.0", "v4.0.0-rc1"] {
            result.available = tag.into();
            assert!(!check(&result));
        }
        result.available = "v4.0.0".into();
        result.source = super::super::RELEASES.into();
        assert!(!check(&result));
    }
}
