//! Checks the published version without updating the executable or delaying the host.

pub(crate) mod upgrade;

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

const BASE: &str = "https://github.com/susumutomita/TenkaCloud/releases";
const RELEASES: &str = "https://api.github.com/repos/susumutomita/TenkaCloud/releases/latest";
const FORMULA: &str =
    "https://raw.githubusercontent.com/susumutomita/homebrew-tap/main/Formula/tenkacloud.rb";
const TIMEOUT: Duration = Duration::from_secs(4);
const MAX_RESPONSE: u64 = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    pub installed: String,
    pub available: String,
    pub homebrew: bool,
}

impl Notice {
    fn print(&self) {
        let how = if self.homebrew {
            "brew update && brew upgrade tenkacloud".to_owned()
        } else {
            format!("{BASE}/tag/{}", self.available)
        };
        crate::output::say(format_args!(
            "TenkaCloud {} is available (installed: {}). When no one is playing, stop TenkaCloud, update it, then start it again. {how}",
            self.available, self.installed,
        ));
    }
}

pub(crate) fn version(tag: &str) -> Option<[u64; 3]> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty()
            || !part.bytes().all(|byte| byte.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

/// Only the official release build has a version tag. A different formula in the
/// Cellar must not be offered an upgrade of the tenkacloud formula.
fn in_homebrew(executable: &Path) -> Option<bool> {
    if !executable
        .components()
        .any(|part| part.as_os_str() == "Cellar")
    {
        return Some(false);
    }
    let formula = executable.ancestors().nth(3)?;
    (executable.ends_with("bin/tenkacloud") && formula.ends_with("Cellar/tenkacloud"))
        .then_some(true)
}

fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("macos-arm64"),
        ("macos", "x86_64") => Some("macos-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        _ => None,
    }
}

fn asset(tag: &str, platform: &str) -> String {
    format!("{BASE}/download/{tag}/tenkacloud-{tag}-{platform}.tar.gz")
}

fn formula_tag(formula: &str, platform: &str) -> Option<String> {
    let opening = format!("{BASE}/download/");
    let mut matching = formula.lines().filter_map(|line| {
        let url = line.trim().strip_prefix("url \"")?.strip_suffix('"')?;
        let (tag, _) = url.strip_prefix(&opening)?.split_once('/')?;
        (url == asset(tag, platform)).then_some(tag)
    });
    let tag = matching.next()?;
    matching.next().is_none().then(|| tag.to_owned())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    state: String,
    browser_download_url: String,
}

fn release_tag(text: &str, platform: &str) -> Option<String> {
    let release: Release = serde_json::from_str(text).ok()?;
    let want = asset(&release.tag_name, platform);
    (!release.prerelease
        && !release.draft
        && release
            .assets
            .iter()
            .any(|asset| asset.state == "uploaded" && asset.browser_download_url == want))
    .then_some(release.tag_name)
}

fn assess(installed: &str, platform: &str, homebrew: bool, text: &str) -> Option<Notice> {
    let available = if homebrew {
        formula_tag(text, platform)?
    } else {
        release_tag(text, platform)?
    };
    (version(&available)? > version(installed)?).then(|| Notice {
        installed: installed.to_owned(),
        available,
        homebrew,
    })
}

fn download(source: &str) -> Option<String> {
    let agent: ureq::Agent = tenkacloud_https::config()
        .ok()?
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .build()
        .into();
    let mut answer = agent
        .get(source)
        .header("User-Agent", "TenkaCloud")
        .call()
        .ok()?;
    if answer.status() != 200 {
        return None;
    }
    answer
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_string()
        .ok()
}

#[derive(Clone, Default)]
pub(crate) enum State {
    #[default]
    Pending,
    Checked(Option<Notice>),
}

pub(crate) fn start(installed: &'static str, data: &Path) -> Option<watch::Receiver<State>> {
    version(installed)?;
    let target = platform()?;
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let homebrew = in_homebrew(&executable)?;
    let source = if homebrew { FORMULA } else { RELEASES };
    let data = data.to_owned();
    let (finished, state) = watch::channel(State::Pending);
    // This thread cannot hold up host startup or shutdown, even if system DNS stalls.
    std::thread::Builder::new()
        .name("tenkacloud-update".to_owned())
        .spawn(move || {
            let notice =
                download(source).and_then(|text| assess(installed, target, homebrew, &text));
            if homebrew {
                let _ = upgrade::remember(&data, target, notice.as_ref());
            }
            finished.send_replace(State::Checked(notice));
        })
        .ok()?;
    let mut terminal = state.clone();
    tokio::task::spawn_local(async move {
        if let Some(notice) = notice(&mut terminal).await {
            notice.print();
        }
    });
    Some(state)
}

pub(crate) async fn notice(state: &mut watch::Receiver<State>) -> Option<Notice> {
    let checked = tokio::time::timeout(
        TIMEOUT,
        state.wait_for(|state| matches!(state, State::Checked(_))),
    )
    .await
    .ok()?
    .ok()?;
    match &*checked {
        State::Pending => None,
        State::Checked(notice) => notice.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_a_newer_stable_version_with_an_asset_is_offered() {
        let response = |tag, draft, prerelease, platform| {
            json!({
                "tag_name": tag, "draft": draft, "prerelease": prerelease,
                "assets": [{ "state": "uploaded", "browser_download_url": asset(tag, platform) }],
            })
            .to_string()
        };
        let platform = "linux-x64";
        let newer = response("v3.10.0", false, false, platform);
        assert_eq!(
            assess("v3.2.0", platform, false, &newer).map(|notice| notice.available),
            Some("v3.10.0".to_owned())
        );
        for body in [
            response("v3.2.0", false, false, platform),
            response("v3.1.0", false, false, platform),
            response("v4.0.0-rc.1", false, true, platform),
            response("v4.0.0", true, false, platform),
            response("v4.0.0", false, false, "macos-arm64"),
            String::new(),
        ] {
            assert_eq!(assess("v3.2.0", platform, false, &body), None);
        }
        assert_eq!(assess("unreleased", platform, false, &newer), None);
        assert_eq!(assess("v3.2.0", platform, true, &newer), None);
    }

    #[test]
    fn homebrew_uses_the_tap_and_the_matching_asset() {
        let line = |tag, platform| format!("    url \"{}\"", asset(tag, platform));
        let installed = "v3.2.0";
        let platform = "macos-arm64";
        let formula = [line(installed, platform), line("v4.0.0", "linux-x64")].join("\n");
        assert_eq!(assess(installed, platform, true, &formula), None);
        let newer = line("v4.0.0", platform);
        assert!(assess(installed, platform, true, &newer).is_some_and(|notice| notice.homebrew));
        assert_eq!(
            assess(installed, platform, true, &format!("{newer}\n{newer}")),
            None
        );
        assert_eq!(
            in_homebrew(Path::new(
                "/opt/homebrew/Cellar/tenkacloud/3.2.0/bin/tenkacloud"
            )),
            Some(true)
        );
        assert_eq!(
            in_homebrew(Path::new("/usr/local/bin/tenkacloud")),
            Some(false)
        );
        assert_eq!(
            in_homebrew(Path::new("/opt/homebrew/Cellar/other/3.2.0/bin/tenkacloud")),
            None
        );
    }

    #[tokio::test]
    async fn a_finished_check_remains_visible_after_the_worker_exits() {
        let (finished, mut state) = watch::channel(State::Pending);
        let next = Notice {
            installed: "v3.2.0".into(),
            available: "v4.0.0".into(),
            homebrew: false,
        };
        finished.send_replace(State::Checked(Some(next.clone())));
        drop(finished);
        assert_eq!(notice(&mut state).await, Some(next));
        let (finished, mut state) = watch::channel(State::Pending);
        drop(finished);
        assert_eq!(notice(&mut state).await, None);
    }
}
