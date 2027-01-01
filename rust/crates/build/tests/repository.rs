//! What a repository promises outside of its programs: the targets of the Makefile, the workflows
//! and the instructions for setting up a host.

use std::collections::BTreeSet;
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

/// Every file at or below a path.
fn files(path: &Path, all: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            files(&entry.unwrap().path(), all);
        }
    } else {
        all.push(path.to_owned());
    }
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
                "deploy",
                "destroy",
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
fn a_function_gets_an_executable_for_linux_whatever_the_operator_works_on() {
    let choices = ["SERVICE=play", "ARGS=--people 200"];
    let deploy = |system: &str| plan(&[&["deploy", system], &choices[..]].concat());
    let linux = deploy("STATIC_TARGET=x86_64-unknown-linux-musl");
    let command = r#"tenkacloud deploy "aws" --name "play""#;
    assert!(
        linux.contains(&format!("release/{command}  --people 200")),
        "{linux}"
    );
    assert!(linux.contains("--target x86_64-unknown-linux-musl") && !linux.contains("docker"));
    let other = deploy("STATIC_TARGET=");
    // The long build waits for the operator's answer, and Docker is missed before the question.
    let with = format!(
        r#"local/{command} --executable ".cache/linux/tenkacloud" --build "make linux-executable" --people 200"#
    );
    assert!(other.contains(&with), "{other}");
    assert!(other.starts_with("docker info") && !other.contains("docker build"));
    let build = plan(&["linux-executable", "STATIC_TARGET="]);
    let file = "docker build --file docker/host/Dockerfile --target file --output .cache/linux/ .";
    assert!(build.contains(file), "{build}");
    let workers = plan(&["deploy", "STATIC_TARGET=", "TO=cloudflare"]);
    assert!(workers.contains(r#"release/tenkacloud deploy "cloudflare" --name "main""#));
    assert!(!workers.contains("docker"));
}

/// `make deploy` on a Mac builds in Docker, which sees only what the list beside the Dockerfile names.
#[test]
fn docker_gets_every_file_that_the_executable_embeds() {
    let list = read("docker/host/Dockerfile.dockerignore");
    let mut sources = Vec::new();
    files(&root().join("rust/crates"), &mut sources);
    let mut outside = BTreeSet::new();
    for source in sources {
        let part = source.strip_prefix(root().join("rust/crates")).unwrap();
        // An image is built without tests.
        if part.iter().nth(1) != Some("src".as_ref()) || part.extension() != Some("rs".as_ref()) {
            continue;
        }
        let text = fs::read_to_string(&source).unwrap();
        let text = text.split("#[cfg(test)]").next().unwrap();
        for file in captures(r#"include(?:_str|_bytes)?!\(\s*"([^"]+)"\s*,?\s*\)"#, text) {
            let file = source.with_file_name(file).canonicalize().unwrap();
            let file = file.strip_prefix(root()).unwrap().to_owned();
            if !file.starts_with("rust") {
                outside.insert(file);
            }
        }
    }
    assert!(!outside.is_empty());
    for file in outside {
        let entry = format!("!{}", file.display());
        assert!(list.lines().any(|line| line == entry), "{entry}");
    }
}

#[test]
fn a_new_key_does_not_stop_the_host() {
    let reset = plan(&["local-reset", "LOCAL_ARGS=--data /tmp/synthetic-host"]);
    assert!(reset.contains("tenkacloud reset --data /tmp/synthetic-host"));
    assert!(!reset.contains("tenkacloud down"));
}

/// Everything is built and checked with Rust alone.
#[test]
fn no_workflow_container_or_target_asks_for_node_or_bun() {
    let mut found = Vec::new();
    for place in [
        ".github",
        ".devcontainer",
        ".githooks",
        "docker",
        "Makefile",
    ] {
        files(&root().join(place), &mut found);
    }
    let runtime = Regex::new(r"(?i)\b(?:setup-)?(?:node|npm|npx|bun|bunx|yarn|pnpm)\b").unwrap();
    for file in found {
        let text = fs::read_to_string(&file).unwrap();
        let found = runtime.find(&text).map(|found| found.as_str());
        assert_eq!(found, None, "{}", file.display());
    }
    assert!(!root().join("package.json").exists());
}

#[test]
fn a_commit_is_checked_before_it_is_made() {
    assert!(plan(&["install"]).contains("git config core.hooksPath .githooks"));
    let hook = root().join(".githooks/pre-commit");
    assert_ne!(hook.metadata().unwrap().permissions().mode() & 0o100, 0);
    assert!(
        fs::read_to_string(hook)
            .unwrap()
            .contains("make before-commit")
    );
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
        ("docs/agent-setup.md", true),
        (".github/workflows/ci.yml", true),
        ("Makefile", true),
    ] {
        let plan = plan(&["before-commit", &format!("CHANGED={changed}")]);
        for lint in ["tool rumdl check", "tool biome check"] {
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
    let pointer = read(".claude/skills/tenkacloud-setup/SKILL.md");
    assert!(pointer.contains("../../../docs/agent-setup.md"));
    let skill = read("docs/agent-setup.md");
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

/// Only the anonymous pull runs after the release. Every build and test must succeed first.
#[test]
fn a_release_is_checked_before_tagging_and_pulled_after_publication() {
    let release = workflow("release-executable.yml");
    let jobs = release["jobs"].as_object().unwrap();
    assert_eq!(jobs["checks"]["uses"], "./.github/workflows/ci.yml");
    assert!(workflow("ci.yml")["on"].get("workflow_call").is_some());

    let mut before = BTreeSet::new();
    let mut waiting = vec!["publish"];
    while let Some(job) = waiting.pop() {
        let needs = &jobs[job]["needs"];
        let one = needs.as_str().into_iter();
        let several = needs.as_array().into_iter().flatten();
        for need in one.chain(several.filter_map(Value::as_str)) {
            if before.insert(need) {
                waiting.push(need);
            }
        }
    }
    let others = jobs.keys().map(String::as_str);
    let required = others.filter(|job| !matches!(*job, "publish" | "anonymous"));
    assert_eq!(before, required.collect());
    let pull = &jobs["anonymous"];
    assert_eq!(pull["needs"], "publish");
    assert_eq!(pull["permissions"], serde_json::json!({}));
    assert!(pull.get("environment").is_none());
    assert_eq!(
        pull["env"]["EXPECTED"],
        "${{ needs.publish.outputs.digest }}"
    );
    let script = steps(pull)[0]["run"].as_str().unwrap();
    assert!(script.contains("--src-no-creds") && script.contains("$EXPECTED"));
    let order = [
        "Check the version on GHCR",
        "Tag the commit",
        "Send the tested image",
        "Publish the release",
    ]
    .map(|name| step(&jobs["publish"], "name", name).unwrap().0);
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(jobs["publish"]["if"], "inputs.publish");
    for (name, job) in jobs {
        for scope in ["contents", "packages"] {
            let writes = job["permissions"][scope] == "write";
            assert_eq!(writes, name == "publish", "{name} {scope}");
        }
    }
    assert_eq!(
        release["permissions"],
        serde_json::json!({ "contents": "read" })
    );

    let (_, check) = step(&jobs["plan"], "name", "Check the version").unwrap();
    let script = check["run"].as_str().unwrap();
    let (main, branch) = ("refs/heads/main", "refs/heads/change");
    for (version, publish, reference, accepted) in [
        ("v3.0.0", "true", main, true),
        ("v3.0.0", "true", branch, false),
        ("v3.0.0", "false", branch, true),
        ("3.0.0", "true", main, false),
        ("v3.0", "false", main, false),
        ("v3.0.0; true", "true", main, false),
    ] {
        let environment = [
            ("VERSION", version),
            ("PUBLISH", publish),
            ("GITHUB_REF", reference),
        ];
        let accepts = bash(script, &environment).status.success();
        assert_eq!(accepts, accepted, "{version} {publish} {reference}");
    }
}

/// Only a job in the environment `release` waits for its reviewer. A run that would publish without
/// that question ends at its start.
#[test]
fn a_release_waits_for_the_owner() {
    let release = workflow("release-executable.yml");
    for (name, job) in release["jobs"].as_object().unwrap() {
        let asks = job["environment"] == "release";
        assert_eq!(asks, name == "publish", "{name}");
    }

    let (_, check) = step(&release["jobs"]["plan"], "name", "Require the approval").unwrap();
    assert_eq!(check["if"], "inputs.publish");
    let script = check["run"].as_str().unwrap();
    let gh = r#"gh() {
        [ "$*" = "api repos/owner/repository/environments/release" ] && printf '%s' "$ENVIRONMENT"
    }"#;
    let script = format!("{gh}\n{script}");
    let environment = |prevented: bool, reviewers: &[&str]| {
        let reviewers = reviewers.iter();
        let reviewers =
            reviewers.map(|login| serde_json::json!({ "reviewer": { "login": login } }));
        serde_json::json!({
            "protection_rules": [
                { "type": "branch_policy" },
                {
                    "type": "required_reviewers",
                    "prevent_self_review": prevented,
                    "reviewers": reviewers.collect::<Vec<_>>(),
                },
            ],
        })
    };
    let missing = serde_json::json!({ "message": "Not Found", "status": "404" });
    let open = serde_json::json!({ "protection_rules": [] });
    for (answer, accepted) in [
        (environment(false, &["owner"]), true),
        // The owner starts the run as well, so nobody could approve it.
        (environment(true, &["owner"]), false),
        (environment(false, &["owner", "other"]), false),
        (environment(false, &["other"]), false),
        (missing, false),
        (open, false),
    ] {
        let answer = answer.to_string();
        let environment = [
            ("ENVIRONMENT", answer.as_str()),
            ("GITHUB_REPOSITORY", "owner/repository"),
            ("GITHUB_REPOSITORY_OWNER", "owner"),
        ];
        let accepts = bash(&script, &environment).status.success();
        assert_eq!(accepts, accepted, "{answer}");
    }
}

/// The definition of a shared step and the code that it installs belong to one revision.
#[test]
fn shared_steps_come_from_the_revision_that_is_checked_out() {
    let release = workflow("release-executable.yml");
    let mut uses = 0;
    for job in release["jobs"].as_object().unwrap().values() {
        if job.get("uses").is_some() {
            continue;
        }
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
