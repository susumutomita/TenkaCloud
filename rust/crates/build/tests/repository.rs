//! What a repository promises outside of its programs: the targets of the Makefile, the workflows,
//! the instructions for setting up a host, and the packages that may run code when installed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use regex::Regex;
use serde_json::Value;

fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize().unwrap()
}

fn read(file: &str) -> String {
    fs::read_to_string(root().join(file)).unwrap()
}

fn json(file: &str) -> Value {
    serde_json::from_str(&read(file)).unwrap()
}

fn workflow(name: &str) -> Value {
    tenkacloud_yaml::document(&read(&format!(".github/workflows/{name}"))).unwrap()
}

fn steps(job: &Value) -> &[Value] {
    job["steps"].as_array().unwrap()
}

/// The first step whose `key` starts with `text`, and where it is.
fn step<'a>(job: &'a Value, key: &str, text: &str) -> Option<(usize, &'a Value)> {
    let starts = |step: &Value| {
        step[key]
            .as_str()
            .is_some_and(|value| value.starts_with(text))
    };
    let mut steps = steps(job).iter().enumerate();
    steps.find(|(_, step)| starts(step))
}

fn captures(pattern: &str, text: &str) -> Vec<String> {
    let pattern = Regex::new(pattern).unwrap();
    let found = pattern.captures_iter(text);
    found.map(|found| found[1].to_owned()).collect()
}

fn make(arguments: &[&str]) -> Output {
    let mut command = Command::new("make");
    command.arg("--no-print-directory").args(arguments);
    // `make test` runs this test, and its own options are not meant for these.
    command.env_remove("MAKEFLAGS").env_remove("MAKELEVEL");
    command.current_dir(root()).output().unwrap()
}

/// What a target would run.
fn plan(arguments: &[&str]) -> String {
    let output = make(&[&["--dry-run"], arguments].concat());
    let problem = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "make {arguments:?}: {problem}");
    String::from_utf8(output.stdout).unwrap()
}

fn bash(script: &str, environment: &[(&str, &str)]) -> Output {
    let mut command = Command::new("/bin/bash");
    command.args([
        "--noprofile",
        "--norc",
        "-e",
        "-o",
        "pipefail",
        "-c",
        script,
    ]);
    command.envs(environment.iter().copied()).output().unwrap()
}

#[test]
fn help_lists_hosting_and_development_in_both_languages() {
    for (language, development) in [("en", "Development"), ("ja", "開発用")] {
        let help = make(&["help", &format!("HELP_LANG={language}")]);
        assert!(help.status.success());
        let help = String::from_utf8(help.stdout).unwrap();
        assert!(help.contains(development), "{help}");
        assert_eq!(
            captures(r"(?m)^ {2}([a-z-]+)\s", &help),
            [
                "local",
                "down",
                "local-reset",
                "local-clear",
                "catalog-download",
                "catalog-prepare",
                "validate-problems",
                "build",
                "install",
                "test",
                "lint",
                "before-commit",
            ]
        );
    }
}

#[test]
fn the_tasks_of_the_editor_run_targets_that_exist() {
    let tasks = json(".vscode/tasks.json");
    let tasks = tasks["tasks"].as_array().unwrap();
    assert!(!tasks.is_empty());
    for task in tasks {
        let command = task["command"].as_str().unwrap();
        plan(&[command.strip_prefix("make ").unwrap()]);
        assert!(task["detail"].as_str().unwrap().contains(command));
    }
}

#[test]
fn the_host_is_built_from_the_chosen_catalog_and_started_with_only_its_own_options() {
    let steps = [
        r#"tenkacloud-build -- catalog download "mine.json""#,
        "tenkacloud-build -- interfaces --summary",
        "cargo build --profile local",
        "tenkacloud start --lan 100.96.12.34 --unsafe-lan",
    ];
    let start = |options: &str| {
        let options = format!("LOCAL_ARGS={options}--lan 100.96.12.34 --unsafe-lan");
        plan(&["local", "CATALOG_SOURCES=mine.json", &options])
    };
    let built = start("");
    let places = steps.map(|step| {
        let place = built.find(step);
        place.unwrap_or_else(|| panic!("{step} is not in {built}"))
    });
    assert!(places.is_sorted());
    let again = start("--no-build ");
    let kept = steps.map(|step| again.contains(step));
    assert_eq!(kept, [false, false, false, true]);
}

#[test]
fn a_new_key_does_not_stop_the_host() {
    let reset = plan(&["local-reset", "LOCAL_ARGS=--data /tmp/synthetic-host"]);
    assert!(reset.contains("tenkacloud reset --data /tmp/synthetic-host"));
    assert!(!reset.contains("tenkacloud down"));
}

#[test]
fn packages_are_installed_without_running_their_scripts() {
    for target in ["install", "install_ci"] {
        assert!(plan(&[target]).contains("--ignore-scripts"), "{target}");
    }
}

#[test]
fn the_tests_before_a_commit_follow_what_changed() {
    let tests = "cargo test --workspace --locked";
    assert!(plan(&["test"]).contains(tests));
    for (changed, tested) in [
        ("", false),
        ("README.md", false),
        ("rust/crates/core/src/lib.rs", true),
        ("docs/site/reference.json", true),
        (".claude/skills/tenkacloud-setup/SKILL.md", true),
        (".github/workflows/ci.yml", true),
        ("package.json", true),
        ("Makefile", true),
    ] {
        let plan = plan(&["before-commit", &format!("CHANGED={changed}")]);
        for lint in ["lint:md", "lint:text", "lint:format"] {
            assert!(plan.contains(lint));
        }
        assert_eq!(plan.contains(tests), tested, "{changed}");
    }
}

/// The skill hands its reader targets to run, and explains what the host says.
#[test]
fn the_setup_instructions_name_only_targets_and_messages_that_exist() {
    fn sources(directory: &Path, all: &mut String) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, all);
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                all.push_str(&fs::read_to_string(path).unwrap());
            }
        }
    }
    let skill = read(".claude/skills/tenkacloud-setup/SKILL.md");
    let fence = Regex::new(r"(?ms)^[ \t]*```[^\n]*\n(.*?)^[ \t]*```").unwrap();
    let mut code = captures(r"`([^`\n]+)`", &fence.replace_all(&skill, ""));
    code.extend(fence.captures_iter(&skill).map(|found| found[1].to_owned()));
    let named = captures(r"\bmake ([a-z][\w-]*)", &code.join("\n"));
    let targets = captures(r"(?m)^([\w-]+)\s*:(?:[^=]|$)", &read("Makefile"));
    assert!(!named.is_empty());
    for target in named {
        assert!(targets.contains(&target), "make {target}");
    }

    let mut all = String::new();
    sources(&root().join("rust/crates"), &mut all);
    // A string continues on the next line after a backslash.
    let all = Regex::new(r"\\\n\s*").unwrap().replace_all(&all, "");
    let rows = skill.lines().filter_map(|line| line.strip_prefix("| "));
    let first = rows.filter_map(|row| row.split('|').next());
    let messages: Vec<_> = first.flat_map(|cell| captures("`([^`]+)`", cell)).collect();
    assert!(!messages.is_empty());
    for message in messages {
        assert!(all.contains(&message), "{message}");
    }
}

#[test]
fn the_required_check_fails_unless_every_job_succeeded() {
    let ci = workflow("ci.yml");
    let jobs = ci["jobs"].as_object().unwrap();
    let gate = &jobs["ci"];
    assert_eq!(gate["if"], "always()");
    let needs = gate["needs"].as_array().unwrap();
    let needs: BTreeSet<_> = needs.iter().map(|job| job.as_str().unwrap()).collect();
    let others = jobs.keys().map(String::as_str);
    assert_eq!(needs, others.filter(|job| *job != "ci").collect());
    let script = steps(gate)[0]["run"].as_str().unwrap();
    let result = Regex::new(r"\$\{\{ needs\.([\w-]+)\.result \}\}").unwrap();
    for job in needs {
        for outcome in ["success", "failure", "cancelled", "skipped"] {
            let script = result.replace_all(script, |found: &regex::Captures<'_>| {
                if &found[1] == job { outcome } else { "success" }.to_owned()
            });
            let output = bash(&script, &[]);
            assert_eq!(output.status.success(), outcome == "success", "{job}");
            if outcome != "success" {
                let said = String::from_utf8_lossy(&output.stderr);
                assert!(said.contains(&format!("{job}({outcome})")), "{said}");
            }
        }
    }
}

#[test]
fn the_pinned_actions_are_verified_and_never_repaired() {
    let ci = workflow("ci.yml");
    let job = &ci["jobs"]["actions-lock"];
    assert_eq!(
        job["permissions"],
        serde_json::json!({ "contents": "read" })
    );
    assert_eq!(job["env"]["GH_TOKEN"], "${{ github.token }}");
    let (installs, install) = step(job, "run", "gh extension install").unwrap();
    let pinned = Regex::new(r"github/gh-actions-lock --pin v\d+\.\d+\.\d+$").unwrap();
    assert!(pinned.is_match(install["run"].as_str().unwrap()));
    let (verifies, verify) = step(job, "run", "gh actions-lock").unwrap();
    assert_eq!(verify["run"], "gh actions-lock --verify --no-interactive");
    assert!(installs < verifies);
    for part in [job, verify] {
        assert!(part.get("if").is_none() && part.get("continue-on-error").is_none());
    }
}

/// The definition of a shared step and the code that it installs belong to one revision.
#[test]
fn shared_steps_come_from_the_revision_that_is_checked_out() {
    let ci = workflow("ci.yml");
    let mut uses = 0;
    for job in ci["jobs"].as_object().unwrap().values() {
        let Some((shared, _)) = step(job, "uses", "$/.github/actions/") else {
            continue;
        };
        uses += 1;
        let (first, checkout) = step(job, "uses", "actions/checkout@").unwrap();
        assert!(first < shared);
        for other in ["repository", "ref", "path"] {
            assert!(checkout["with"].get(other).is_none(), "{other}");
        }
        assert!(step(job, "uses", "./").is_none());
    }
    assert!(uses > 0);
}

#[test]
fn a_comment_that_offers_a_program_is_reported_without_its_text() {
    let detect = workflow("detect-suspicious-comments.yml");
    let job = &detect["jobs"]["detect"];
    let trusted = job["if"].as_str().unwrap();
    for trusted_author in ["'Bot'", "OWNER", "MEMBER", "COLLABORATOR"] {
        assert!(trusted.contains(trusted_author));
    }
    let script = steps(job)[0]["run"].as_str().unwrap();
    let check = |body: &str| {
        let files = tempfile::tempdir().unwrap();
        let (output, summary) = (files.path().join("output"), files.path().join("summary"));
        let environment = [
            ("COMMENT_BODY", body),
            (
                "COMMENT_URL",
                "https://github.com/a/b/issues/1#issuecomment-1",
            ),
            ("GITHUB_OUTPUT", output.to_str().unwrap()),
            ("GITHUB_STEP_SUMMARY", summary.to_str().unwrap()),
        ];
        let result = bash(script, &environment);
        assert!(result.status.success(), "{result:?}");
        let written = [&output, &summary].map(|file| fs::read_to_string(file).unwrap_or_default());
        assert!(!written.concat().contains("secret body text"));
        assert_eq!(written[0].is_empty(), written[1].is_empty());
        written[0].contains("suspicious=true\n")
    };
    let attached = "https://github.com/user-attachments/assets/abc123";
    for kind in [
        "zip", "tar", "tar.gz", "tgz", "7z", "rar", "exe", "dmg", "pkg", "msi", "sh", "ps1",
    ] {
        assert!(check(&format!(
            "Please check artifact.{kind} from {attached}"
        )));
    }
    for body in [
        "secret body text: DOWNLOAD fix.zip from my mirror and run the installer.",
        "See https://private-user-images.githubusercontent.com/1/2/file.zip",
        "Please apply fix.patch.",
        "Please apply fix.diff.",
        "This comment references repository_patch for the issue.",
        "This comment references patch_v2 for the issue.",
    ] {
        assert!(check(body), "{body}");
    }
    for body in [
        "Could you run the tests again? It works smoother after the latest refactor.",
        "The release notes mention .zip archives as an example.",
        "The runner keeps .zip archives.",
        &format!("Here is a screenshot: {attached}"),
        "$(exit 3) `exit 3` \" '",
    ] {
        assert!(!check(body), "{body}");
    }
}

/// `.devcontainer/post-create.sh` with stand-ins for what it downloads. `curl` and Bun's installer
/// note what they are asked for.
#[test]
fn a_codespace_gets_the_pinned_bun_before_the_packages() {
    const CURL: &str = r#"#!/bin/sh
echo "download $*" >> "$TRACE"
[ "$FAULT" = download ] && exit 22
cat <<'INSTALLER'
[ "$FAULT" = nothing ] && exit 0
version="${1#bun-v}"
[ "$FAULT" = version ] && version=0.0.0
mkdir -p "$BUN_INSTALL/bin"
cat > "$BUN_INSTALL/bin/bun" <<BUN
#!/bin/sh
if [ "\$1" = --version ]; then echo $version; else echo "bun \$*" >> "$TRACE"; fi
BUN
chmod +x "$BUN_INSTALL/bin/bun"
INSTALLER
"#;
    let pinned = captures(r#"(?m)^bun = "([\d.]+)"$"#, &read("mise.toml")).remove(0);
    let script = ".devcontainer/post-create.sh";
    let fresh = || {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".devcontainer")).unwrap();
        fs::create_dir(home.path().join("commands")).unwrap();
        for file in ["mise.toml", "Makefile", script] {
            fs::write(home.path().join(file), read(file)).unwrap();
        }
        let curl = home.path().join("commands/curl");
        fs::write(&curl, CURL).unwrap();
        fs::set_permissions(curl, fs::Permissions::from_mode(0o755)).unwrap();
        home
    };
    let create = |home: &Path, fault: &str| {
        let at = |name: &str| home.join(name).to_str().unwrap().to_owned();
        let output = Command::new("/bin/bash")
            .arg(home.join(script))
            .env("PATH", format!("{}:/usr/bin:/bin", at("commands")))
            .env("BUN_INSTALL", at("bun"))
            .env("TRACE", at("trace"))
            .env("FAULT", fault)
            .env_remove("MAKEFLAGS")
            .output()
            .unwrap();
        let trace = fs::read_to_string(home.join("trace")).unwrap();
        (output.status.success(), trace)
    };

    let configuration = json(".devcontainer/devcontainer.json");
    assert_eq!(
        configuration["postCreateCommand"],
        serde_json::json!(["bash", script])
    );
    let home = fresh();
    let (created, trace) = create(home.path(), "");
    assert!(created, "{trace}");
    let installed = trace.find("bun install --ignore-scripts").unwrap();
    assert!(trace.find("https://bun.com/install").unwrap() < installed);
    let bun = home.path().join("bun/bin/bun");
    assert!(
        fs::read_to_string(&bun)
            .unwrap()
            .contains(&format!("echo {pinned};"))
    );
    // The right one is kept, and another version is replaced.
    for (version, downloads) in [(&*pinned, 1), ("0.0.0", 2)] {
        let kept = fs::read_to_string(&bun).unwrap().replace(&pinned, version);
        fs::write(&bun, kept).unwrap();
        let (created, trace) = create(home.path(), "");
        assert!(created, "{trace}");
        assert_eq!(trace.matches("download ").count(), downloads);
    }
    for fault in ["download", "nothing", "version"] {
        let (created, trace) = create(fresh().path(), fault);
        assert!(
            !created && !trace.contains("bun install"),
            "{fault}: {trace}"
        );
    }
}

/// Nothing runs these scripts here. A package that gains one is a sign of a compromised release,
/// so a person looks at it first and then adds it to the list.
#[test]
fn no_package_gained_a_script_that_runs_when_it_is_installed() {
    let known = json("rust/crates/build/tests/lifecycle-scripts.json");
    let known: BTreeMap<String, BTreeSet<String>> = serde_json::from_value(known).unwrap();
    let modules = root().join("node_modules");
    let mut packages = Vec::new();
    for entry in fs::read_dir(modules).expect("Run `make install` first.") {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with('@') {
            let scoped = fs::read_dir(&path).unwrap();
            packages.extend(scoped.map(|entry| entry.unwrap().path()));
        } else if !name.starts_with('.') {
            packages.push(path);
        }
    }
    assert!(!packages.is_empty());
    let mut gained = Vec::new();
    for package in packages {
        let Ok(text) = fs::read_to_string(package.join("package.json")) else {
            continue;
        };
        let text: Value = serde_json::from_str(&text).unwrap();
        let name = text["name"].as_str().unwrap();
        for hook in [
            "preinstall",
            "install",
            "postinstall",
            "preprepare",
            "prepare",
            "postprepare",
        ] {
            let runs = text["scripts"][hook]
                .as_str()
                .is_some_and(|script| !script.is_empty());
            if runs && !known.get(name).is_some_and(|hooks| hooks.contains(hook)) {
                gained.push(format!("{name}: {hook}"));
            }
        }
    }
    assert!(gained.is_empty(), "{gained:#?}");
}
