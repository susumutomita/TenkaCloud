//! `tenkacloud pack`, as a problem author and their CI run it.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use regex::Regex;
use serde_json::{Value, json};

/// The exit code, and what was printed.
fn pack(directory: &Path, arguments: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkacloud"));
    command.current_dir(directory).arg("pack").args(arguments);
    // Nothing here has an account of AWS.
    command.env_remove("AWS_ACCESS_KEY_ID");
    let ended = command.output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = ended.status.code().unwrap();
    (code, text(ended.stdout), text(ended.stderr))
}

fn report(directory: &Path) -> (i32, Value) {
    let (code, printed, _) = pack(directory, &["validate", "my-pack", "--json"]);
    (code, serde_json::from_str(&printed).unwrap())
}

#[test]
fn an_author_creates_a_pack_and_finds_what_they_broke() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (code, printed, _) = pack(home, &["init", "my-pack", "--runtime", "gcp/infra-manager"]);
    assert_eq!(code, 0);
    assert!(printed.contains("tenkacloud pack validate my-pack"));
    let manifest = home.join("my-pack/tenkacloud-pack.json");
    let created = fs::read_to_string(&manifest).unwrap();
    assert!(created.contains("infra-manager"));

    let (code, invalid) = report(home);
    assert_eq!(code, 1);
    assert_eq!(
        invalid["diagnostics"][0]["code"],
        "PROBLEM_INSTRUCTIONS_MISSING"
    );
    let file = home.join("my-pack/problems/challenges/hello-world/metadata.json");
    let mut metadata: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    metadata["instructions"] = "Read the output and submit the flag.".into();
    metadata["scoring"] = json!({"kind":"flag","flagOutputKey":"Flag","points":100});
    fs::write(file, metadata.to_string()).unwrap();
    let (code, printed, _) = pack(home, &["validate", "my-pack"]);
    assert_eq!(
        (code, printed.contains("hello-world")),
        (0, true),
        "{printed}"
    );
    let (code, mut valid) = report(home);
    let digest = valid["contentDigest"].take();
    assert_eq!(digest.as_str().unwrap().len(), 64);
    let expected = json!({
        "ok": true, "packId": "com.example.starter", "packVersion": "0.1.0",
        "contentDigest": null, "problemIds": ["hello-world"], "diagnostics": [],
    });
    assert_eq!((code, valid), (0, expected));
    // What is not published does not count.
    fs::create_dir_all(home.join("my-pack/node_modules")).unwrap();
    fs::write(home.join("my-pack/node_modules/x"), "").unwrap();
    fs::write(home.join("my-pack/.hidden"), "").unwrap();
    assert_eq!(report(home).1["contentDigest"], digest);
    fs::write(home.join("my-pack/README.md"), "mine").unwrap();
    assert_ne!(report(home).1["contentDigest"], digest);

    fs::write(&manifest, created.replace("\"0.1.0\"", "\"first\"")).unwrap();
    let (code, printed, _) = pack(home, &["validate", "my-pack"]);
    assert_eq!(code, 1);
    assert!(printed.contains("[PACK_MANIFEST_INVALID] tenkacloud-pack.json:version"));
    let (code, found) = report(home);
    assert_eq!((code, &found["ok"]), (1, &json!(false)));
    assert_eq!(found["diagnostics"][0]["path"], "version");

    let (code, _, refused) = pack(home, &["init", "my-pack"]);
    assert_eq!((code, refused.contains("my-pack")), (2, true));
    assert!(fs::read_to_string(&manifest).unwrap().contains("first"));
}

#[test]
fn an_author_tests_the_scoring_of_a_problem_of_their_own() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let own = "my-pack/problems/challenges/mine";
    assert_eq!(pack(home, &["init", "my-pack"]).0, 0);
    let (code, printed, _) = pack(home, &["example", own]);
    assert_eq!((code, printed.contains("tests/flag.json")), (0, true));
    assert_eq!(pack(home, &["example", own]).0, 2);
    let (code, printed, _) = pack(home, &["test", "my-pack"]);
    assert_eq!((code, printed.contains("Passed: 4. Failed: 0.")), (0, true));
    let (code, printed, _) = pack(home, &["verify-tutorial", "my-pack"]);
    assert_eq!(
        (code, printed.contains("mine/metadata.json:title")),
        (1, true)
    );

    let change = |file: &str, changes: &[(&str, &str)]| {
        let file = home.join(own).join(file);
        let mut text = fs::read_to_string(&file).unwrap();
        for (from, to) in changes {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, to);
        }
        fs::write(file, text).unwrap();
    };
    change("tests/flag.json", &[("\"success\"", "\"failure\"")]);
    let (code, printed, _) = pack(home, &["test", "my-pack", "--json"]);
    let found: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(
        (code, &found["passed"], &found["failed"]),
        (1, &json!(3), &json!(1))
    );
    assert_eq!(found["results"][0]["score"], "success");
    change(
        "metadata.json",
        &[
            ("はじめての問題", "Mine"),
            ("SSM パラメータ", "Mine"),
            ("Systems Manager", "Look at the"),
        ],
    );
    change("template.yaml", &[("TC{${FlagSeed}}", "MINE{${FlagSeed}}")]);
    let (code, printed, _) = pack(home, &["verify-tutorial", "my-pack"]);
    assert_eq!(
        (
            code,
            printed.contains("Checkpoint: TC{CUSTOM-CHALLENGE:mine}")
        ),
        (0, true)
    );
}

#[test]
fn a_command_that_checks_nothing_is_not_taken_for_an_invalid_pack() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (code, found) = report(home);
    assert_eq!(code, 2);
    assert_eq!(found["diagnostics"][0]["code"], "PACK_DIR_MISSING");
    let unusable = [
        vec![],
        vec!["validate"],
        vec!["validate", "--json"],
        vec!["validate", "my-pack", "--store", "x"],
        vec!["init"],
        vec!["init", "my-pack", "--runtime"],
        vec!["init", "my-pack", "--runtime", "aws/sam"],
        vec!["install", "my-pack"],
        vec!["test", "my-pack"],
        vec!["test"],
        vec!["example", "--json"],
        vec!["deploy"],
        vec!["deploy", "--team", "alpha"],
        vec!["destroy", "my-pack"],
    ];
    for arguments in unusable {
        let (code, printed, told) = pack(home, &arguments);
        assert_eq!((code, printed.as_str()), (2, ""), "{arguments:?}");
        assert!(!told.is_empty(), "{arguments:?}");
    }
    assert!(!home.join("my-pack").exists());
    assert_eq!(pack(home, &["--help"]).0, 0);
}

#[test]
fn a_trial_begins_only_with_a_problem_and_an_account() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    assert_eq!(pack(home, &["init", "my-pack"]).0, 0);
    let problem = "my-pack/problems/challenges/first-secret";
    for command in ["deploy", "destroy"] {
        let refused = |arguments: &[&str]| {
            let (code, printed, reason) = pack(home, &[&[command], arguments].concat());
            assert_eq!((code, printed.as_str()), (2, ""));
            reason
        };
        assert!(refused(&[problem]).contains("AWS_ACCESS_KEY_ID"));
        assert!(refused(&[problem, "--team", "No Team"]).contains("cannot be the name"));
        assert!(refused(&[problem, "elsewhere"]).contains("no directory elsewhere"));
        assert!(refused(&[problem, "--stack", "x"]).contains("--stack"));
    }
}

/// `docs/site/reference.json` holds the tables of the manual for authors.
#[test]
fn the_manual_lists_the_commands_the_codes_and_the_fields_as_they_are() {
    let reference = include_str!("../../../../docs/site/reference.json");
    let reference: Value = serde_json::from_str(reference).unwrap();
    let column = |table: &str, name: &str| -> Vec<String> {
        let rows = reference[table].as_array().unwrap().iter();
        rows.map(|row| row[name].as_str().unwrap().to_owned())
            .collect()
    };
    let home = tempfile::tempdir().unwrap();
    let home = home.path();

    let (_, usage, _) = pack(home, &["help"]);
    let printed = usage
        .lines()
        .map(|line| line.trim_start_matches("Usage:").trim());
    let mut printed: Vec<_> = printed.filter(|line| !line.is_empty()).collect();
    printed.sort_unstable();
    assert_eq!(column("cliCommands", "usage"), printed);
    for (name, usage) in column("cliCommands", "name").iter().zip(printed) {
        assert_eq!(usage.split(' ').nth(2), Some(name.as_str()));
    }

    let validator = concat!(
        include_str!("../../catalog/src/pack/mod.rs"),
        include_str!("../../catalog/src/schema.rs"),
        include_str!("../../catalog/src/acquire.rs"),
        include_str!("../src/catalogs.rs"),
    );
    let codes = Regex::new(r#""((?:PACK|PROBLEM|RUNTIME)_[A-Z_]+)""#).unwrap();
    let codes: BTreeSet<_> = codes
        .captures_iter(validator)
        .map(|found| found[1].to_owned())
        .collect();
    assert_eq!(
        column("validationErrors", "code"),
        codes.into_iter().collect::<Vec<_>>()
    );

    assert_eq!(pack(home, &["init", "my-pack"]).0, 0);
    let manifest = home.join("my-pack/tenkacloud-pack.json");
    let problem = home.join("my-pack/problems/challenges/first-secret/metadata.json");
    let mut metadata: Value = serde_json::from_slice(&fs::read(&problem).unwrap()).unwrap();
    metadata["instructions"] = "Read the output and submit the flag.".into();
    metadata["scoring"] = json!({"kind":"flag","flagOutputKey":"Flag","points":100});
    fs::write(problem, metadata.to_string()).unwrap();
    let created: Value = serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    let found = |changed: &Value| {
        fs::write(&manifest, changed.to_string()).unwrap();
        let (_, report) = report(home);
        let found = report["diagnostics"].as_array().unwrap().iter();
        found
            .map(|found| found["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let mut unknown = created.clone();
    for field in reference["manifestFields"].as_array().unwrap() {
        let name = field["name"].as_str().unwrap();
        let mut without = created.clone();
        without.as_object_mut().unwrap().remove(name);
        let expected = if field["required"] == true {
            vec![name]
        } else {
            vec![]
        };
        assert_eq!(found(&without), expected);
        unknown.as_object_mut().unwrap().remove(name);
    }
    // Nothing that a new pack has is left out of the manual.
    assert_eq!(unknown, json!({}));
}

#[test]
fn validates_plain_catalogs_and_collects_docker_failures() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
    let folder = root.join("my-pack/challenges/sample-container");
    fs::create_dir_all(&folder).unwrap();
    let source = samples.join("challenges/sample-container");
    for file in ["metadata.json", "README.md", "README.ja.md"] {
        fs::copy(source.join(file), folder.join(file)).unwrap();
    }
    let (code, result) = report(root);
    assert_eq!(code, 1);
    assert_eq!(result["diagnostics"][0]["code"], "PROBLEM_NOT_OFFERED");
    assert_eq!(
        result["diagnostics"][0]["file"],
        "challenges/sample-container/metadata.json"
    );
    assert!(result["packId"].is_null());
    assert_eq!(result["diagnostics"][0]["path"], "runtime.entry");
    let sibling = root.join("my-pack/challenges/other-container");
    fs::create_dir_all(sibling.join("local")).unwrap();
    let original = fs::read_to_string(source.join("metadata.json")).unwrap();
    fs::write(
        sibling.join("metadata.json"),
        original.replace("sample-container", "other-container"),
    )
    .unwrap();
    for file in ["README.md", "README.ja.md"] {
        fs::copy(source.join(file), sibling.join(file)).unwrap();
    }
    fs::write(
        sibling.join("local/docker-compose.yml"),
        "synthetic-private-value: [",
    )
    .unwrap();
    let (code, bad) = report(root);
    assert_eq!(code, 1);
    assert_eq!(bad["diagnostics"].as_array().unwrap().len(), 2);
    assert!(!bad.to_string().contains("synthetic-private-value"));
    assert!(!bad.to_string().contains(".incoming-"));
    let file = folder.join("metadata.json");
    let mut metadata: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    metadata["difficulty"] = "invalid".into();
    metadata["id"] = "wrong".into();
    metadata["instructions"] = " ".into();
    fs::write(file, metadata.to_string()).unwrap();
    let (code, result) = report(root);
    assert_eq!(code, 1);
    let codes: Vec<_> = result["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["code"])
        .collect();
    for expected in [
        "PROBLEM_ID_MISMATCH",
        "PROBLEM_INSTRUCTIONS_MISSING",
        "PROBLEM_METADATA_INVALID",
        "PROBLEM_NOT_OFFERED",
    ] {
        assert!(codes.iter().any(|code| **code == expected), "{result}");
    }
}

#[test]
fn playable_starters_pass_both_checks_before_any_edits() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    for (dir, runtime) in [
        ("first", "aws/cloudformation"),
        ("coffee", "docker/compose"),
    ] {
        assert_eq!(pack(home, &["init", dir, "--runtime", runtime]).0, 0);
        for check in ["validate", "test"] {
            let (status, out, err) = pack(home, &[check, dir]);
            assert_eq!(status, 0, "{out} {err}");
        }
        assert_eq!(
            fs::read_to_string(home.join(dir).join("CLAUDE.md")).unwrap(),
            "@AGENTS.md\n"
        );
    }
    assert_eq!(
        pack(home, &["schema"]).1,
        tenkacloud_catalog::METADATA_SCHEMA
    );
    assert_eq!(pack(home, &["example", "Bad_ID"]).0, 2);
    assert!(!home.join("Bad_ID").exists());
}
