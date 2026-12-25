//! `tenkacloud pack`, as a problem author and their CI run it.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

/// The exit code, and what was printed.
fn pack(directory: &Path, arguments: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkacloud"));
    command.current_dir(directory).arg("pack").args(arguments);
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

    let (code, printed, _) = pack(home, &["validate", "my-pack"]);
    assert_eq!((code, printed.contains("hello-world")), (0, true));
    let valid = json!({ "ok": true, "problemIds": ["hello-world"], "diagnostics": [] });
    assert_eq!(report(home), (0, valid));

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
    ];
    for arguments in unusable {
        let (code, printed, told) = pack(home, &arguments);
        assert_eq!((code, printed.as_str()), (2, ""), "{arguments:?}");
        assert!(!told.is_empty(), "{arguments:?}");
    }
    assert!(!home.join("my-pack").exists());
    assert_eq!(pack(home, &["--help"]).0, 0);
}
