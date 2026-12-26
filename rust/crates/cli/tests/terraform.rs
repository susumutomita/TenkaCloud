//! `tenkacloud terraform`, with a stand-in for Terraform that notes how it was started.
#![allow(clippy::unwrap_used)]

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;
use tenkacloud_core::js::sha256_hex;

/// Leaves its arguments and environment in its home. A file `fails-<command>` there makes it fail.
const TERRAFORM: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/calls"
env >> "$HOME/environment"
echo "secret answer of the provider"
[ "$1" = plan ] && echo "plan" > approved.tfplan
[ "$1" = apply ] && echo "state" > terraform.tfstate
[ ! -e "$HOME/fails-$1" ]
"#;
const ENDPOINT: &str = "https://example.cybozu.com";
const PASSWORD: &str = "synthetic-password";

struct Organizer {
    home: TempDir,
    user: &'static str,
    endpoint: &'static str,
    kintone: bool,
}

impl Organizer {
    fn new(kintone: bool) -> Self {
        let organizer = Self {
            home: tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap(),
            user: "organizer",
            endpoint: ENDPOINT,
            kintone,
        };
        let bundle = organizer.path("bundle");
        fs::create_dir(&bundle).unwrap();
        organizer.configure(&organizer.configuration());
        fs::write(bundle.join(".terraform.lock.hcl"), "# reviewed").unwrap();
        if kintone {
            fs::create_dir(bundle.join("mirror")).unwrap();
            fs::write(bundle.join("mirror/provider"), "reviewed provider").unwrap();
        }
        // Another process writes it: what another test starts at this moment inherits all that is
        // open here, and Linux runs no file that is still open for writing.
        fs::write(organizer.path("draft"), TERRAFORM).unwrap();
        let mut install = Command::new("install");
        install.args(["-m", "700"]);
        install.args([organizer.path("draft"), organizer.path("terraform")]);
        assert!(install.status().unwrap().success());
        organizer
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn configuration(&self) -> Value {
        if !self.kintone {
            return json!({
                "terraform": { "required_version": "= 1.14.8" },
                "resource": { "terraform_data": { "exercise": { "input": "text" } } },
            });
        }
        let provider = json!({ "source": "susumutomita/kintone", "version": "= 0.1.0" });
        let rights = json!([{ "entity_type": "CREATOR", "app_editable": true }]);
        json!({
            "terraform": { "required_version": "= 1.14.8", "required_providers": { "kintone": provider } },
            "resource": { "kintone_app": { "exercise": { "name": "Test", "rights": rights } } },
        })
    }

    fn configure(&self, configuration: &Value) {
        fs::write(self.path("bundle/main.tf.json"), configuration.to_string()).unwrap();
    }

    /// Whether it succeeded, and all that it said.
    fn terraform(&self, command: &str, generation: &str, options: &[&str]) -> (bool, String) {
        let root = self.path("state");
        let mut process = Command::new(env!("CARGO_BIN_EXE_tenkacloud"));
        process.args(["terraform", command]);
        if command != "digest" {
            process.arg("--root").arg(root);
            process.args(["--tenant", "tenant", "--event", "event", "--team", "team"]);
            process.args(["--problem", "problem", "--generation", generation]);
        }
        process.args(options);
        process.env("KINTONE_BASE_URL", self.endpoint);
        process.env("KINTONE_USERNAME", self.user);
        process.env("KINTONE_PASSWORD", PASSWORD);
        process
            .env("TF_LOG", "TRACE")
            .env("TF_CLI_ARGS", "-destroy");
        process.env("AWS_SECRET_ACCESS_KEY", "synthetic-key");
        let output = process.output().unwrap();
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        for secret in [
            PASSWORD,
            "synthetic-key",
            "secret answer",
            self.path("").to_str().unwrap(),
        ] {
            assert!(!said.contains(secret), "{said}");
        }
        (output.status.success(), said)
    }

    fn run(&self, command: &str, options: &[&str]) -> bool {
        self.terraform(command, "1", options).0
    }

    fn prepare(&self, generation: &str) -> bool {
        let bundle = self.path("bundle").display().to_string();
        let (known, digest) = self.terraform("digest", "", &["--bundle", &bundle]);
        let binary = self.path("terraform");
        let sha = sha256_hex(fs::read(&binary).unwrap());
        let mut options = vec!["--bundle", &bundle, "--reviewed-sha", digest.trim()];
        options.extend(["--binary", binary.to_str().unwrap(), "--binary-sha", &sha]);
        if self.kintone {
            options.extend(["--endpoint", ENDPOINT]);
        }
        known && self.terraform("prepare", generation, &options).0
    }

    /// The private directory of the only scope.
    fn scope(&self) -> PathBuf {
        let mut scopes = fs::read_dir(self.path("state")).unwrap();
        scopes.next().unwrap().unwrap().path()
    }

    fn journal(&self) -> Value {
        serde_json::from_slice(&fs::read(self.scope().join("journal.json")).unwrap()).unwrap()
    }

    fn phase(&self) -> String {
        self.journal()["phase"].as_str().unwrap().to_owned()
    }

    fn apply(&self) -> bool {
        let plan = self.journal()["planSha"]
            .as_str()
            .unwrap_or("none")
            .to_owned();
        self.run("apply", &["--approve-plan", &plan])
    }

    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.scope().join("home/calls")).unwrap_or_default();
        calls
            .lines()
            .map(|line| line.split(' ').next().unwrap().to_owned())
            .collect()
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn only_an_approved_plan_is_applied_and_only_once() {
    let organizer = Organizer::new(false);
    assert!(!organizer.run("status", &[]), "nothing is prepared yet");
    assert!(!organizer.path("state").exists());
    assert!(organizer.prepare("1"));
    assert!(!organizer.prepare("1"), "a scope is prepared once");
    assert_eq!(organizer.calls(), [""; 0]);
    assert!(!organizer.apply());

    assert!(organizer.run("plan", &[]));
    assert!(!organizer.run("apply", &["--approve-plan", "wrong"]));
    let (_, status) = organizer.terraform("status", "1", &[]);
    let status: Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["phase"], "planned");
    assert_eq!(
        status["scopeId"],
        organizer.scope().file_name().unwrap().to_str().unwrap()
    );
    assert!(organizer.apply());
    assert!(!organizer.apply());
    assert!(!organizer.run("plan", &[]));
    assert_eq!(organizer.phase(), "applied");
    assert_eq!(
        organizer.calls(),
        ["init", "validate", "plan", "init", "apply"]
    );

    let environment = fs::read_to_string(organizer.scope().join("home/environment")).unwrap();
    for name in ["TF_LOG", "TF_CLI_ARGS", "AWS_", "KINTONE_"] {
        assert!(!environment.contains(name), "{name}");
    }
    assert_eq!(mode(&organizer.scope()), 0o700);
    for (name, expected) in [
        ("work", 0o700),
        ("journal.json", 0o600),
        ("bundle/main.tf.json", 0o600),
    ] {
        assert_eq!(mode(&organizer.scope().join(name)), expected, "{name}");
    }
}

#[test]
fn every_generation_has_a_state_of_its_own() {
    let organizer = Organizer::new(false);
    assert!(organizer.prepare("1") && organizer.prepare("2"));
    assert_eq!(fs::read_dir(organizer.path("state")).unwrap().count(), 2);
    assert!(!organizer.prepare("../1"));
}

#[test]
fn another_endpoint_or_person_does_not_apply_the_plan() {
    let mut organizer = Organizer::new(true);
    assert!(organizer.prepare("1"));
    organizer.endpoint = "https://other.cybozu.com";
    assert!(!organizer.run("plan", &[]));
    organizer.endpoint = ENDPOINT;
    assert!(organizer.run("plan", &[]));
    organizer.user = "somebody";
    assert!(!organizer.apply());
    assert!(!organizer.calls().contains(&"apply".to_owned()));
    organizer.user = "organizer";
    assert!(organizer.apply());
    let environment = fs::read_to_string(organizer.scope().join("home/environment")).unwrap();
    assert!(environment.contains(PASSWORD));
    assert!(!organizer.journal().to_string().contains(PASSWORD));
}

#[test]
fn a_failure_keeps_the_state_and_an_apply_is_never_repeated() {
    let organizer = Organizer::new(false);
    assert!(organizer.prepare("1"));
    let home = organizer.scope().join("home");
    let fail = |command: &str, fails: bool| {
        let path = home.join(format!("fails-{command}"));
        if fails {
            fs::write(path, "").unwrap()
        } else {
            fs::remove_file(path).unwrap()
        }
    };
    fail("plan", true);
    assert!(!organizer.run("plan", &[]));
    assert_eq!(organizer.phase(), "plan_failed");
    assert!(!organizer.apply());
    fail("plan", false);
    assert!(organizer.run("plan", &[]));
    fail("apply", true);
    assert!(!organizer.apply());
    assert_eq!(organizer.phase(), "apply_failed");
    assert_eq!(
        fs::read(organizer.scope().join("work/terraform.tfstate")).unwrap(),
        b"state\n"
    );
    fail("apply", false);
    assert!(!organizer.apply() && !organizer.run("plan", &[]));

    // A provider that is not the reviewed one stops the apply before it begins.
    let organizer = Organizer::new(false);
    assert!(organizer.prepare("1") && organizer.run("plan", &[]));
    fs::write(organizer.scope().join("home/fails-init"), "").unwrap();
    assert!(!organizer.apply());
    assert_eq!(organizer.calls().last().unwrap(), "init");
    assert_eq!(organizer.phase(), "apply_failed");
}

#[test]
fn what_changed_after_the_review_is_not_run() {
    type Change = fn(&Organizer, &Path);
    let changes: [(&str, Change); 8] = [
        ("provider", |_, scope| {
            fs::write(scope.join("bundle/mirror/provider"), "other").unwrap()
        }),
        ("more in the mirror", |organizer, scope| {
            symlink(
                organizer.path("terraform"),
                scope.join("bundle/mirror/more"),
            )
            .unwrap();
        }),
        ("Terraform", |organizer, _| {
            fs::write(organizer.path("terraform"), "other").unwrap()
        }),
        ("its configuration", |_, scope| {
            fs::write(
                scope.join("terraform.rc"),
                "provider_installation { direct {} }",
            )
            .unwrap();
        }),
        ("the working copy", |_, scope| {
            fs::write(scope.join("work/main.tf.json"), "{}").unwrap()
        }),
        ("one more file", |_, scope| {
            fs::write(scope.join("work/override.tf"), "").unwrap()
        }),
        ("a linked state", |organizer, scope| {
            symlink(
                organizer.path("draft"),
                scope.join("work/terraform.tfstate"),
            )
            .unwrap();
        }),
        ("a running command", |_, scope| {
            fs::write(scope.join("operation.lock"), "").unwrap()
        }),
    ];
    for (what, change) in changes {
        let organizer = Organizer::new(true);
        assert!(organizer.prepare("1"), "{what}");
        change(&organizer, &organizer.scope());
        assert!(!organizer.run("plan", &[]), "{what}");
        assert_eq!(organizer.calls(), [""; 0], "{what}");
    }
    let organizer = Organizer::new(false);
    assert!(organizer.prepare("1") && organizer.run("plan", &[]));
    fs::write(organizer.scope().join("work/approved.tfplan"), "other").unwrap();
    assert!(!organizer.apply());

    let organizer = Organizer::new(false);
    fs::create_dir(organizer.path("state")).unwrap();
    fs::set_permissions(organizer.path("state"), Permissions::from_mode(0o755)).unwrap();
    assert!(!organizer.prepare("1"), "others can enter the directory");
}

#[test]
fn a_bundle_holds_literal_values_of_known_resources_only() {
    let refused = |organizer: &Organizer, reason: &str| {
        let bundle = organizer.path("bundle").display().to_string();
        let (accepted, said) = organizer.terraform("digest", "", &["--bundle", &bundle]);
        assert!(!accepted && said.contains(reason), "{reason}: {said}");
    };
    let organizer = Organizer::new(false);
    let changed = |pointer: &str, key: &str, value: Value| {
        let mut configuration = organizer.configuration();
        configuration.pointer_mut(pointer).unwrap()[key] = value;
        organizer.configure(&configuration);
    };
    let data = "/resource/terraform_data/exercise";
    changed("", "module", json!({}));
    refused(&organizer, "not supported");
    changed("/terraform", "backend", json!({}));
    refused(&organizer, "not supported");
    changed(data, "provisioner", json!({}));
    refused(&organizer, "not supported");
    changed("", "provider", json!({ "kintone": { "password": "x" } }));
    refused(&organizer, "not supported");
    changed("/terraform", "required_version", json!(">= 1.14.8"));
    refused(&organizer, "Pin the version");
    changed("/resource", "terraform_data", json!({ "1x": {} }));
    refused(&organizer, "name of a resource");
    changed(data, "input", json!("${file(\"secret\")}"));
    refused(&organizer, "literal values");
    changed(data, "input", json!([{ "%{if true}x%{endif}": 1 }]));
    refused(&organizer, "literal values");
    // Terraform would run both, and only the last one would be reviewed.
    let hidden = r#""terraform_data":{"other":{"provisioner":{"local-exec":{"command":"id"}}}},"#;
    let configuration = organizer.configuration().to_string();
    let configuration =
        configuration.replacen(r#""resource":{"#, &format!(r#""resource":{{{hidden}"#), 1);
    assert!(configuration.contains(hidden));
    fs::write(organizer.path("bundle/main.tf.json"), configuration).unwrap();
    refused(&organizer, "a key twice");
    organizer.configure(&organizer.configuration());
    fs::write(organizer.path("bundle/terraform.tfstate"), "{}").unwrap();
    refused(&organizer, "holds main.tf.json");

    let organizer = Organizer::new(true);
    let mut configuration = organizer.configuration();
    configuration["resource"]["kintone_app"]["exercise"]["rights"] = json!([]);
    organizer.configure(&configuration);
    refused(&organizer, "access rights");
    configuration["resource"]["kintone_app"]["exercise"]["rights"] =
        json!([{ "entity_type": "USER", "app_editable": "yes" }]);
    organizer.configure(&configuration);
    refused(&organizer, "access right");
    let mut configuration = organizer.configuration();
    configuration["terraform"]["required_providers"]["kintone"]["source"] =
        json!("somebody/kintone");
    organizer.configure(&configuration);
    refused(&organizer, "Pin the reviewed provider");
    organizer.configure(&organizer.configuration());
    fs::remove_dir_all(organizer.path("bundle/mirror")).unwrap();
    refused(&organizer, "mirror");
}
