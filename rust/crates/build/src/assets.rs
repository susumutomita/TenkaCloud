//! What problems bring along for the page of participants: their panels and diagrams.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use tenkacloud_catalog::{CatalogStore, Snapshot, problem_directories, read_metadata};
use tenkacloud_core::coordination::is_reviewed_battle;
use tenkacloud_core::js;

use crate::javascript::{self, Metafile};
use crate::{Built, parts};

/// What panels are written with.
const REACT: [&str; 3] = ["react", "react-dom", "scheduler"];

/// What `/problem-assets.json` says. `rust/crates/portal/src/assets.rs` reads it.
#[derive(Debug, PartialEq, Serialize)]
struct ProblemAssets {
    panels: BTreeMap<String, Panel>,
    diagrams: BTreeMap<String, Diagram>,
}

#[derive(Debug, PartialEq, Serialize)]
struct Panel {
    script: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    style: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
struct Diagram {
    ja: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    en: Option<String>,
}

pub fn build(root: &Path, store: &CatalogStore, output: &Path) -> Built<()> {
    let sources = panel_sources(&store.retained()?)?;
    let assets = ProblemAssets {
        panels: build_panels(root, output, &sources)?,
        diagrams: copy_diagrams(output, &store.selected()?)?,
    };
    let text = serde_json::to_string(&assets)?;
    Ok(fs::write(output.join("problem-assets.json"), text)?)
}

fn name_of(problem: &Path) -> &str {
    let name = problem.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

/// A panel is written by the author of a problem, so its module is only known here.
#[derive(Debug)]
struct PanelSource {
    /// The problem and the path that its public catalog entry names, which includes the edition.
    key: String,
    name: String,
    file: PathBuf,
}

/// Every reviewed panel, in every edition that an event may still be pinned to. Adding metadata
/// alone never makes the code of a problem executable in a browser.
fn panel_sources(editions: &[Snapshot]) -> Built<Vec<PanelSource>> {
    let mut sources = Vec::new();
    for edition in editions {
        let digest = edition.revision.digest();
        for problem in problem_directories(&edition.problem_root)? {
            let id = name_of(&problem);
            if !problem.starts_with(edition.problem_root.join("battles")) || !is_reviewed_battle(id)
            {
                continue;
            }
            let metadata = Value::Object(read_metadata(&problem)?);
            let slots = metadata["dashboard"]["slots"].as_object();
            for (slot, file) in slots.into_iter().flatten() {
                let file = file.as_str().ok_or("A panel is not named by its file.")?;
                let public = match file.strip_prefix("portal/") {
                    Some(rest) => format!("portal/{digest}/{rest}"),
                    None => file.to_owned(),
                };
                sources.push(PanelSource {
                    key: format!("{id}/{public}"),
                    name: format!("{id}-{slot}"),
                    file: problem.join(file),
                });
            }
        }
    }
    Ok(sources)
}

/// Gives each panel an entry that puts it on the page, all of them with the same React.
fn build_panels(
    root: &Path,
    output: &Path,
    sources: &[PanelSource],
) -> Built<BTreeMap<String, Panel>> {
    let mut metafile = Metafile::default();
    // The address of a panel changes with the path of its entry, so that path stays the same.
    let entries = output.join("panel-entries");
    fs::create_dir_all(&entries)?;
    let host = root.join("rust/crates/portal/js/panel.js");
    let modules = parts::modules(root, &REACT)?;
    let mut arguments = vec![
        format!("--outdir={}", output.join("assets/panels").display()),
        "--entry-names=[name]-[hash]".to_owned(),
        "--chunk-names=[name]-[hash]".to_owned(),
        "--asset-names=[name]-[hash]".to_owned(),
        "--splitting".to_owned(),
        "--jsx=automatic".to_owned(),
        "--define:process.env.NODE_ENV=\"production\"".to_owned(),
        format!("--alias:react={}", modules.join("react").display()),
        format!("--alias:react-dom={}", modules.join("react-dom").display()),
    ];
    for (index, PanelSource { name, file, .. }) in sources.iter().enumerate() {
        let entry = entries.join(format!("{index}.js"));
        fs::write(
            &entry,
            format!(
                "import Panel from {};\nimport {{ mount }} from {};\nexport default (...rest) => mount(Panel, ...rest);\n",
                serde_json::to_string(file)?,
                serde_json::to_string(&host)?,
            ),
        )?;
        arguments.push(format!("{name}={}", entry.display()));
    }
    if !sources.is_empty() {
        metafile = javascript::bundle(root, &REACT, &arguments)?;
    }
    fs::remove_dir_all(&entries)?;
    for input in metafile.inputs.keys().map(Path::new) {
        if !input.starts_with(&entries) {
            assert_reviewed_module(input.strip_prefix(root).unwrap_or(input))?;
        }
    }
    javascript::write_licenses(output, &metafile)?;
    let address = |file: &str| -> Built<String> {
        let file = Path::new(file).strip_prefix(output)?.to_str();
        Ok(format!("/{}", file.ok_or("A panel has no UTF-8 name.")?))
    };
    let mut panels = BTreeMap::new();
    for (file, about) in &metafile.outputs {
        let Some(entry) = about.entry_point.as_deref().map(Path::new) else {
            continue;
        };
        let number = entry.strip_prefix(&entries)?.file_stem();
        let number = number.and_then(|number| number.to_str()?.parse::<usize>().ok());
        let source = &sources[number.ok_or("esbuild built another entry.")?];
        let style = about.css_bundle.as_deref().map(address).transpose()?;
        panels.insert(
            source.key.clone(),
            Panel {
                script: address(file)?,
                style,
            },
        );
    }
    Ok(panels)
}

/// The modules of problems that somebody reviewed for the browser, below `battles/`.
static REVIEWED: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        r"^(?:ac26-)?crypto-battle/(?:portal/[^/]+\.(?:tsx?|css)|game/src/[^/]+\.ts)$",
        r"^pi-siege/portal/(?:StatusPanel\.tsx|content(?:\.en)?\.ts|localize\.ts|style\.css)$",
        r"^(?:session-defense|tenant-boundary-duel)/portal/(?:StatusPanel\.tsx|style\.css)$",
        r"^forensic-casebook/portal/(?:StatusPanel\.tsx|styles\.ts)$",
    ]
    .map(pattern)
});
static OF_A_PROBLEM: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|/)(?:problems|catalog-store|pack-store)/"));
static BELOW_BATTLES: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?:^|/)(?:problems|snapshots/[a-f0-9]{64}(?:/.+?)??)/battles/(.+)$")
});
static SERVER_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:ac26-)?crypto-battle/game/src/(?:reducer|fixtures|prng|secret|seed)")
});

#[allow(clippy::expect_used, reason = "a test compiles every pattern")]
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a pattern")
}

/// Refuses a module of a problem that nobody reviewed for the browser. esbuild reports every
/// module that it took, so an import that an author adds to a panel later is found here too.
fn assert_reviewed_module(file: &Path) -> Built<()> {
    let file = file.to_str().ok_or("A module has no UTF-8 name.")?;
    if !OF_A_PROBLEM.is_match(file) {
        return Ok(());
    }
    let module = BELOW_BATTLES
        .captures(file)
        .and_then(|found| Some(found.get(1)?.as_str()))
        .unwrap_or_default();
    if SERVER_ONLY.is_match(module) {
        return Err(format!("Server-only game code entered the browser: {file}").into());
    }
    if !REVIEWED.iter().any(|reviewed| reviewed.is_match(module)) {
        return Err(format!("Unreviewed problem content entered the browser: {file}").into());
    }
    Ok(())
}

/// Problems that need no container, besides the reviewed Battles.
const WITHOUT_CONTAINER: [&str; 3] = [
    "challenges/hello-world",
    "battles/hello-world-battle",
    "challenges/kintone-aruaru",
];

/// Whether this machine can host the problem, so that a browser may get its diagram.
fn is_offered(category: &str, id: &str, metadata: &Value) -> bool {
    let [runtime, scoring] = ["runtime", "scoring"].map(|section| &metadata[section]);
    let in_containers = runtime["provider"] == "docker"
        && runtime["engine"] == "compose"
        && (scoring["kind"] == "verify" || scoring["kind"] == "multi-verify");
    in_containers
        || (category == "battles" && is_reviewed_battle(id))
        || WITHOUT_CONTAINER.contains(&format!("{category}/{id}").as_str())
}

fn copy_diagrams(output: &Path, editions: &[Snapshot]) -> Built<BTreeMap<String, Diagram>> {
    let directory = output.join("assets/diagrams");
    fs::create_dir_all(&directory)?;
    let mut diagrams = BTreeMap::new();
    for edition in editions {
        for problem in problem_directories(&edition.problem_root)? {
            let id = name_of(&problem);
            let category = problem.parent().map(name_of).unwrap_or_default();
            if !is_offered(category, id, &Value::Object(read_metadata(&problem)?)) {
                continue;
            }
            let copy = |name: &str| -> Built<Option<String>> {
                let file = problem.join(name);
                if !file.exists() {
                    return Ok(None);
                }
                let content = fs::read(file)?;
                let name = format!("{id}-{}.svg", &js::sha256_hex(&content)[..16]);
                fs::write(directory.join(&name), content)?;
                Ok(Some(format!("/assets/diagrams/{name}")))
            };
            let en = copy("diagram.en.svg")?;
            if let Some(ja) = copy("diagram.svg")? {
                diagrams.insert(id.to_owned(), Diagram { ja, en });
            }
        }
    }
    Ok(diagrams)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;
    use tempfile::TempDir;
    use tenkacloud_catalog::{LocalRevision, Revision};

    use super::*;

    fn write(path: PathBuf, content: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// An edition whose panel takes a rule of its game along.
    fn edition(rule: &str, digest: char) -> (TempDir, Snapshot) {
        let directory = tempfile::tempdir().unwrap();
        let problem_root = directory.path().canonicalize().unwrap().join("problems");
        let battle = problem_root.join("battles/crypto-battle");
        let metadata = json!({
            "id": "crypto-battle",
            "name": "Crypto Battle",
            "dashboard": { "slots": { "main-panel": "portal/StatusPanel.tsx" } },
        });
        write(battle.join("metadata.json"), metadata.to_string());
        let panel = format!(
            r#"import {{ useState }} from "react";
import {{ rule }} from "../game/src/{rule}";
import "./style.css";
export default function StatusPanel() {{
  const [text] = useState(rule);
  return <p className="rule">{{text}}</p>;
}}"#
        );
        write(battle.join("portal/StatusPanel.tsx"), panel);
        write(battle.join("portal/style.css"), ".rule { color: red; }");
        let game = battle.join(format!("game/src/{rule}.ts"));
        write(game, r#"export const rule = "first rule";"#);
        let digest = digest.to_string().repeat(64);
        let snapshot = Snapshot {
            revision: Revision::Local(LocalRevision {
                path: problem_root.display().to_string(),
                commit: digest[..40].to_owned(),
                digest,
                problems_root: "problems".to_owned(),
            }),
            directory: directory.path().to_owned(),
            problem_root,
        };
        (directory, snapshot)
    }

    fn build(output: &Path, editions: &[&Snapshot]) -> Built<BTreeMap<String, Panel>> {
        let editions: Vec<Snapshot> = editions.iter().copied().cloned().collect();
        build_panels(&crate::root()?, output, &panel_sources(&editions)?)
    }

    fn output() -> (TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().canonicalize().unwrap().join("portal");
        (directory, output)
    }

    #[test]
    fn a_panel_is_found_under_the_name_that_the_public_catalog_gives_it() {
        let (_kept, edition) = edition("rules", 'd');
        let key = format!(
            "crypto-battle/portal/{}/StatusPanel.tsx",
            edition.revision.digest()
        );
        let sources = panel_sources(std::slice::from_ref(&edition)).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].key, key);

        let (_kept, output) = output();
        let panels = build(&output, &[&edition]).unwrap();
        let Panel { script, style } = &panels[&key];
        let place = "/assets/panels/crypto-battle-main-panel-";
        assert!(
            script.starts_with(place) && script.ends_with(".js"),
            "{script}"
        );
        let style = style.as_deref().unwrap().trim_start_matches('/');
        let style = fs::read_to_string(output.join(style)).unwrap();
        assert!(style.contains(".rule{color:red}"), "{style}");
        assert!(!output.join("panel-entries").exists());
        // What a browser gets carries the licenses of the packages in it.
        let licenses = fs::read(output.join("third-party-licenses.json")).unwrap();
        let licenses: Value = serde_json::from_slice(&licenses).unwrap();
        let licenses = licenses.as_array().unwrap();
        let names: Vec<&str> = licenses
            .iter()
            .map(|one| one["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["react", "react-dom", "scheduler"]);
        for license in licenses {
            assert!(license["text"].as_str().unwrap().contains("MIT License"));
        }
    }

    #[test]
    fn a_change_anywhere_below_a_panel_changes_its_address() {
        let (_kept, edition) = edition("rules", 'd');
        let (_kept, output) = output();
        let address = || {
            let panels = build(&output, &[&edition]).unwrap();
            panels.into_values().next().unwrap().script
        };
        let before = address();
        assert_eq!(address(), before);
        let rules = "battles/crypto-battle/game/src/rules.ts";
        write(
            edition.problem_root.join(rules),
            r#"export const rule = "second rule";"#,
        );
        assert_ne!(address(), before);
    }

    #[test]
    fn panels_of_all_editions_share_one_react() {
        let [(_first, first), (_second, second)] = [edition("rules", 'a'), edition("rules", 'b')];
        let (_kept, output) = output();
        let panels = build(&output, &[&first, &second]).unwrap();
        assert_eq!(panels.len(), 2);
        let files = fs::read_dir(output.join("assets/panels")).unwrap();
        let with_react = files.filter(|file| {
            let path = file.as_ref().unwrap().path();
            path.extension().is_some_and(|ending| ending == "js")
                && fs::read_to_string(path)
                    .unwrap()
                    .contains("react.transitional.element")
        });
        assert_eq!(with_react.count(), 1);
    }

    #[test]
    fn the_rules_that_only_the_host_may_know_never_reach_a_browser() {
        let (_kept, edition) = edition("reducer", 'd');
        let (_kept, output) = output();
        let refused = build(&output, &[&edition]).unwrap_err().to_string();
        assert!(refused.starts_with("Server-only game code"), "{refused}");
        assert!(!output.join("third-party-licenses.json").exists());
    }

    fn places() -> [String; 4] {
        let snapshot = format!(".tenkacloud/catalog-store/snapshots/{}", "a".repeat(64));
        [
            "problems/battles".to_owned(),
            "/repo/problems/battles".to_owned(),
            format!("{snapshot}/content/battles"),
            format!("{snapshot}/battles"),
        ]
    }

    const PANELS: [(&str, &[&str]); 5] = [
        (
            "crypto-battle",
            &[
                "portal/StatusPanel.tsx",
                "portal/style.css",
                "game/src/ladder.ts",
            ],
        ),
        (
            "forensic-casebook",
            &["portal/StatusPanel.tsx", "portal/styles.ts"],
        ),
        (
            "pi-siege",
            &[
                "portal/StatusPanel.tsx",
                "portal/content.ts",
                "portal/content.en.ts",
                "portal/localize.ts",
                "portal/style.css",
            ],
        ),
        (
            "session-defense",
            &["portal/StatusPanel.tsx", "portal/style.css"],
        ),
        (
            "tenant-boundary-duel",
            &["portal/StatusPanel.tsx", "portal/style.css"],
        ),
    ];

    fn refusal(file: &str) -> String {
        let refused = assert_reviewed_module(Path::new(file));
        refused
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn the_reviewed_panels_may_enter_a_browser_from_every_edition() {
        for place in places() {
            for (id, files) in PANELS {
                for file in files {
                    assert_eq!(refusal(&format!("{place}/{id}/{file}")), "");
                }
            }
        }
        assert_eq!(refusal("node_modules/react/index.js"), "");
    }

    #[test]
    fn the_server_side_of_a_battle_never_enters_a_browser() {
        for place in places() {
            let refused = refusal(&format!("{place}/crypto-battle/game/src/secret.ts"));
            assert!(refused.starts_with("Server-only game code"), "{refused}");
            for (id, _) in PANELS {
                for file in [
                    "metadata.json",
                    "game/index.ts",
                    "coordination/plugin.ts",
                    "dev/server.ts",
                    "tests/game.test.ts",
                    "README.md",
                    "portal/private/answers.ts",
                ] {
                    let refused = refusal(&format!("{place}/{id}/{file}"));
                    assert!(
                        refused.starts_with("Unreviewed problem content"),
                        "{refused}"
                    );
                }
            }
        }
    }

    #[test]
    fn nothing_of_an_unreviewed_problem_or_of_an_installed_pack_enters_a_browser() {
        let nested = format!(
            "{}/unreviewed-battle/battles/crypto-battle/portal/StatusPanel.tsx",
            places()[3]
        );
        for file in [
            "problems/battles/unreviewed-battle/portal/StatusPanel.tsx",
            "problems/battles/hello-world-battle/template.yaml",
            "problems/battles/unreviewed-battle/battles/crypto-battle/portal/StatusPanel.tsx",
            &nested,
            "problems/challenges/sqli-demo/local/server.py",
            "problems/challenges/hello-world/template.yaml",
            ".tenkacloud/pack-store/battles/crypto-battle/portal/StatusPanel.tsx",
        ] {
            assert!(
                refusal(file).starts_with("Unreviewed problem content"),
                "{file}"
            );
        }
    }

    #[test]
    fn browsers_get_diagrams_of_problems_that_this_machine_can_host() {
        let docker = |kind: &str| {
            let runtime = json!({ "provider": "docker", "engine": "compose" });
            json!({ "runtime": runtime, "scoring": { "kind": kind } })
        };
        let aws = json!({ "scoring": { "kind": "flag" } });
        for (category, id, metadata, offered) in [
            ("challenges", "sqli-demo", docker("verify"), true),
            ("battles", "any", docker("multi-verify"), true),
            ("challenges", "sqli-demo", docker("flag"), false),
            ("challenges", "hello-world", aws.clone(), true),
            ("battles", "hello-world", aws.clone(), false),
            ("battles", "pi-siege", aws.clone(), true),
            ("challenges", "pi-siege", aws.clone(), false),
            ("challenges", "sqli-demo", aws, false),
        ] {
            assert_eq!(
                is_offered(category, id, &metadata),
                offered,
                "{category}/{id}"
            );
        }
    }
}
