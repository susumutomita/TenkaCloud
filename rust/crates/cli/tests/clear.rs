//! `tenkacloud clear` against a stopped host's data.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;

use serde_json::json;
use tempfile::TempDir;
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{HostedEvent, Job, JobStatus, Team};
use tenkacloud_core::store::HostStore;
use tenkacloud_host::clear::{ClearOptions, clear_history};
use tenkacloud_sqlite::LocalDatabase;

const DOCKER: &str = r#"#!/bin/sh
case " $* " in
  *" down "*) printf '%s\n' "$*" >> "$HOME/calls"
    if [ -f "$HOME/failure" ]; then echo sensitive-value >&2; exit 1; fi ;;
esac
exit 0
"#;
const JOBS: [&str; 2] = ["first", "second"];

/// A stopped host with one event, one team, two halted environments and an organizer's settings.
struct Stopped {
    home: TempDir,
}

fn private(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

impl Stopped {
    fn new() -> Self {
        let stopped = Self {
            home: tempfile::tempdir().expect("home"),
        };
        for directory in ["data", "data/runtimes", "problem", "bin"] {
            private(&stopped.home.path().join(directory)).expect("directory");
        }
        let docker = stopped.home.path().join("bin/docker");
        // Another process writes it: what another test starts at this moment inherits all that is
        // open here, and Linux runs no file that is still open for writing.
        let draft = stopped.home.path().join("docker");
        fs::write(&draft, DOCKER).expect("docker");
        let mut install = std::process::Command::new("install");
        install.args(["-m", "700"]).args([&draft, &docker]);
        assert!(install.status().expect("install").success());
        stopped.with_store(|store| {
            store.put_event(&event("Synthetic clear"))?;
            store.put_team(&team())?;
            store.ensure_organizer_key([7; 32])?;
            JOBS.iter()
                .try_for_each(|id| store.put_job(&stopped.job(id)))
        });
        for id in JOBS {
            let runtime = stopped.runtime(id);
            private(&runtime).expect("runtime");
            let owner = format!("tenkacloud-runtime-v1:{id}\n");
            fs::write(runtime.join(".tenkacloud-runtime-owner"), owner).expect("owner");
            let seed = format!("{}\n", "1".repeat(64));
            fs::write(runtime.join("problem-secrets.key"), seed).expect("seed");
        }
        stopped
    }
    fn data(&self) -> PathBuf {
        self.home.path().join("data")
    }
    fn runtime(&self, job_id: &str) -> PathBuf {
        self.data().join("runtimes").join(job_id)
    }
    fn job(&self, id: &str) -> Job {
        let problem = self.home.path().join("problem");
        let definition = json!({
            "composeText": "services:\n  app:\n    image: alpine:3.21\n    ports: [\"127.0.0.1:18080:8080\"]\n",
            "hashes": {},
            "problem": {
                "problemId": id, "name": "Problem", "description": "", "instructions": "",
                "problemDir": problem, "composePath": problem.join("compose.yml"),
                "composeProjectName": "tc-local-problem",
                "challengeEndpoints": { "web": "http://127.0.0.1:18080" },
                "verifyUrl": "http://127.0.0.1:18080/verify", "secretEnv": [],
                "scoring": { "kind": "verify", "points": 10, "wrongAnswerPenalty": 0, "hints": [] },
            },
        });
        let compose = self.runtime(id).join(format!("tch-{id}.compose.yml"));
        let unit = json!({
            "problemId": id, "offset": 1000, "composePath": compose,
            "composeProjectName": format!("tch-{id}"), "secretEnv": [],
            "projectDirectory": problem, "remappedComposePath": compose,
        });
        serde_json::from_value(json!({
            "jobId": id, "eventId": "event", "teamId": "team", "problemId": id,
            "definition": definition.to_string(), "offset": 1000, "status": "STOPPED",
            "unit": unit.to_string(),
        }))
        .expect("job")
    }
    fn database(&self) -> Rc<LocalDatabase> {
        let path = self.data().join("hosting.sqlite");
        Rc::new(LocalDatabase::open(&path).expect("database"))
    }
    fn with_store<T>(&self, work: impl FnOnce(&HostStore) -> Result<T>) -> T {
        let store = HostStore::open(self.database()).expect("store");
        let result = work(&store);
        store.close().expect("close");
        fs::set_permissions(
            self.data().join("hosting.sqlite"),
            Permissions::from_mode(0o600),
        )
        .expect("permissions");
        result.expect("store")
    }
    fn exec(&self, sql: &str) {
        let database = self.database();
        database.exec(sql).expect("sql");
        database.close().expect("close");
    }
    fn events(&self) -> usize {
        self.with_store(|store| Ok(store.events()?.len()))
    }
    fn settings(&self) -> String {
        let database = self.database();
        let rows = database.query("SELECT * FROM host_settings ORDER BY key", &[]);
        database.close().expect("close");
        format!("{:?}", rows.expect("settings"))
    }
    fn bytes(&self) -> Vec<u8> {
        fs::read(self.data().join("hosting.sqlite")).expect("database")
    }
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.home.path().join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }
    fn clear(&self, options: &[&str]) -> (bool, String) {
        let home = self.home.path();
        let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_tenkacloud"));
        command.env_clear().env("HOME", home).env("PATH", path);
        command.arg("clear").arg("--data").arg(self.data());
        command.args(options).stdin(Stdio::null());
        let Output {
            status,
            stdout,
            stderr,
        } = command.output().expect("tenkacloud");
        let text = [stdout, stderr].concat();
        (
            status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }
    /// Clears with `yes` as the answer to the question, after `meanwhile`.
    fn confirm(&self, yes: bool, meanwhile: impl FnOnce()) -> (Result<()>, String) {
        let options = ClearOptions {
            directory: self.data(),
            plan: false,
            yes: false,
            help: false,
        };
        let mut lines = Vec::new();
        let mut write = |line| lines.push(line);
        let answer = |_: &str| {
            meanwhile();
            Ok(yes)
        };
        let engine = |_: &Path, _: &Rc<HostStore>| fail!("Docker was asked for.");
        let data = self.data();
        let work = clear_history(&data, &options, &mut write, answer, engine);
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let result = runtime.expect("runtime").block_on(work);
        (result, lines.join("\n"))
    }
}

fn event(name: &str) -> HostedEvent {
    serde_json::from_value(json!({
        "eventId": "event", "name": name, "status": "READY", "createdAt": "2026-01-01",
        "updatedAt": "2026-01-01", "expiresAt": 2_000_000_000, "scoringLocked": false,
        "scoreboardFreezeMinutes": 0, "problems": [],
    }))
    .expect("event")
}

fn team() -> Team {
    serde_json::from_value(json!({
        "eventId": "event", "teamId": "team", "internalSlug": "team", "displayName": "Team",
        "loginKey": "fixture-participant-secret", "snapshot": null, "score": 9,
        "completedProblems": 1, "scoreEvents": [],
    }))
    .expect("team")
}

#[test]
fn a_plan_or_a_refusal_changes_nothing() {
    let host = Stopped::new();
    let before = host.bytes();
    let (done, plan) = host.clear(&["--plan"]);
    assert!(done, "{plan}");
    for expected in [
        "hosting.sqlite",
        "Delete 1 events, 1 teams, 2 jobs",
        r#"Event "event": "Synthetic clear""#,
        r#"job="first" project="tch-first""#,
        "Remove owned generated runtime directory",
        "problem-secrets.key",
        "writable layers, volumes and networks",
    ] {
        assert!(plan.contains(expected), "{expected}: {plan}");
    }
    assert!(!plan.contains("fixture-participant-secret") && !plan.contains(&"1".repeat(64)));
    let (done, refused) = host.clear(&[]);
    assert!(
        !done && refused.contains("interactive terminal"),
        "{refused}"
    );
    let (result, lines) = host.confirm(false, || {});
    assert!(result.is_ok() && lines.ends_with("local history and Docker data are unchanged."));
    assert!(!host.clear(&["--purge"]).0);
    assert_eq!(host.bytes(), before);
    assert!(host.calls().is_empty() && host.runtime("first").exists());
}

#[test]
fn a_confirmed_clear_removes_history_and_environments_and_keeps_organizer_access() {
    let host = Stopped::new();
    let settings = host.settings();
    let (done, text) = host.clear(&["-y"]);
    assert!(done, "{text}");
    assert!(text.contains("Organizer access and settings retained"));
    let calls = host.calls();
    assert_eq!(calls.len(), 2);
    for (call, id) in calls.iter().zip(JOBS) {
        assert!(call.contains(&format!("-p tch-{id} ")), "{call}");
        assert!(call.contains("down --volumes --remove-orphans"), "{call}");
        assert!(!host.runtime(id).exists());
    }
    assert_eq!(host.events(), 0);
    assert_eq!(host.settings(), settings);
}

#[test]
fn a_failed_removal_keeps_history_and_a_retry_continues() {
    let host = Stopped::new();
    let failure = host.home.path().join("failure");
    fs::write(&failure, "").expect("failure");
    let (done, text) = host.clear(&["--yes"]);
    assert!(!done && text.contains("all event/history rows are retained"));
    assert!(
        text.contains(r#"job="first" project="tch-first"; Docker Compose down failed"#),
        "{text}"
    );
    assert!(!text.contains("sensitive-value"));
    assert_eq!(host.events(), 1);
    host.with_store(|store| {
        assert!(store.job("first")?.unit.is_some());
        let mut second = store.job("second")?;
        (second.unit, second.status) = (None, JobStatus::Deleted);
        store.put_job(&second)
    });
    fs::remove_file(&failure).expect("failure");
    fs::remove_file(host.home.path().join("calls")).expect("calls");
    let (done, text) = host.clear(&["--yes"]);
    assert!(done, "{text}");
    assert_eq!(host.calls().len(), 1);
    assert_eq!(host.events(), 0);
    assert!(!host.runtime("second").exists());
}

#[test]
fn unknown_state_is_refused_before_anything_is_removed() {
    let trigger =
        "CREATE TRIGGER erase AFTER DELETE ON host_events BEGIN DELETE FROM host_settings; END";
    for (sql, message) in [
        (
            "CREATE TABLE unknown(value TEXT)",
            "Unknown database tables",
        ),
        (trigger, "Unexpected database trigger"),
    ] {
        let host = Stopped::new();
        host.exec(sql);
        let (done, text) = host.clear(&["--yes"]);
        assert!(!done && text.contains(message), "{text}");
        assert!(host.calls().is_empty() && host.runtime("first").exists());
    }
    let host = Stopped::new();
    for (kind, message) in [
        ("cloudformation", r#"AWS ownership remains for job "first""#),
        ("cloud", r#"Cloud ownership remains for job "first""#),
        (
            "application",
            r#"The application of job "first" may still run"#,
        ),
    ] {
        host.with_store(|store| {
            let mut job = store.job("first")?;
            job.definition = json!({ "kind": kind }).to_string().into();
            store.put_job(&job)
        });
        let (done, text) = host.clear(&["--yes"]);
        assert!(!done && text.contains(message), "{text}");
    }
    fs::write(host.runtime("second").join("notes"), "mine").expect("notes");
    host.with_store(|store| store.put_job(&host.job("first")));
    let (done, text) = host.clear(&["--yes"]);
    assert!(!done && text.contains("Unknown runtime file"), "{text}");
    assert!(host.calls().is_empty());
    assert_eq!(host.events(), 1);
}

#[test]
fn what_changed_while_confirming_is_not_cleared() {
    let host = Stopped::new();
    let (result, _) = host.confirm(true, || {
        host.with_store(|store| store.put_event(&event("Changed while confirming")));
    });
    let refusal = result.expect_err("refused").to_string();
    assert!(refusal.starts_with("Local state changed while confirming"));
    let (result, _) = host.confirm(true, || {
        fs::remove_file(host.runtime("first").join("problem-secrets.key")).expect("seed");
    });
    let refusal = result.expect_err("refused").to_string();
    assert!(refusal.starts_with("Runtime file targets changed"));
    assert_eq!(host.events(), 1);
}

#[test]
fn a_failed_deletion_keeps_every_row_and_remembers_removed_environments() {
    let host = Stopped::new();
    host.exec(
        "ALTER TABLE host_accounts ADD COLUMN protected TEXT REFERENCES host_events(id); \
         INSERT INTO host_accounts VALUES('account', '{}', 'event')",
    );
    let (done, text) = host.clear(&["--yes"]);
    assert!(
        !done && text.contains("FOREIGN KEY constraint failed"),
        "{text}"
    );
    host.with_store(|store| {
        assert_eq!(store.events()?.len(), 1);
        assert_eq!(store.team("team")?.score.0, 9.0);
        let jobs = store.all_jobs()?;
        assert!(
            jobs.iter()
                .all(|job| job.unit.is_none() && job.status == JobStatus::Deleted)
        );
        assert_eq!(jobs.len(), 2);
        Ok(())
    });
    host.exec("UPDATE host_accounts SET protected=NULL");
    let (done, text) = host.clear(&["--yes"]);
    assert!(done, "{text}");
    assert_eq!(host.calls().len(), 2);
    assert_eq!(host.events(), 0);
}
