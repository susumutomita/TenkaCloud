//! `tenkacloud clear` against a stopped host's data.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;

use serde_json::json;
use tempfile::TempDir;
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{AwsTarget, EventStatus, HostedEvent, Job, JobStatus, Team};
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

/// A stopped host with one event, one team and an organizer's settings.
struct Stopped {
    home: TempDir,
}

fn private(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

impl Stopped {
    fn without_containers() -> Self {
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
            Ok(())
        });
        stopped
    }
    fn new() -> Self {
        let stopped = Self::without_containers();
        stopped.with_store(|store| {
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
    fn add_stack(&self, id: &str) {
        self.with_store(|store| {
            let mut team = store.team("team")?;
            team.aws = Some(AwsTarget {
                account_id: "000000000000".into(),
                role_name: "TenkaCloud-SimulatorDeploy-Role".into(),
                simulator_authority: None,
            });
            store.put_team(&team)?;
            let unit = json!({
                "kind": "cloudformation", "accountId": "000000000000",
                "roleArn": "arn:aws:iam::000000000000:role/TenkaCloud-SimulatorDeploy-Role",
                "region": "ap-northeast-1", "stackName": format!("tc-{id}"),
                "stackId": format!("arn:aws:cloudformation:ap-northeast-1:000000000000:stack/tc-{id}/123"),
                "outputs": { "Flag": "fixture-stack-secret" },
            });
            let job = serde_json::from_value(json!({
                "jobId": id, "eventId": "event", "teamId": "team", "problemId": id,
                "definition": r#"{"kind":"cloudformation"}"#, "offset": 0,
                "status": "COMPLETE", "unit": unit.to_string(),
            }))?;
            store.put_job(&job)
        });
    }
    fn simulator_file(&self, name: &str) -> PathBuf {
        self.state_file("simulator", name)
    }
    fn state_file(&self, child: &str, name: &str) -> PathBuf {
        let directory = self.data().join(child);
        private(&directory).expect("simulator");
        let file = directory.join(name);
        fs::write(&file, name).expect("state");
        fs::set_permissions(&file, Permissions::from_mode(0o600)).expect("private");
        file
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
    assert!(
        result.is_ok()
            && lines.ends_with("Local history, Docker data and Simulator data are unchanged.")
    );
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
fn one_clear_removes_the_bundled_account_and_keeps_settings_and_connections() {
    let host = Stopped::without_containers();
    host.add_stack("playing");
    host.add_stack("creating");
    let account: tenkacloud_core::model::CompetitorAccount = serde_json::from_value(json!({
        "awsAccountId": "000000000000", "region": "ap-northeast-1",
        "competitorRoleName": "TenkaCloud-SimulatorDeploy-Role", "verified": true,
        "createdAt": "2026-01-01", "updatedAt": "2026-01-01",
    }))
    .expect("account");
    let mut other = account.clone();
    other.aws_account_id = "123456789012".into();
    other.competitor_role_name = "CompetitorDeployRole".into();
    host.with_store(|store| {
        store.put_account(&account)?;
        store.put_account(&other)?;
        let mut job = store.job("creating")?;
        let mut unit = tenkacloud_core::cloud::StackUnit::of(&job)?;
        unit.stack_id = None;
        unit.outputs = None;
        job.unit = Some(serde_json::to_string(&unit)?);
        job.status = JobStatus::InProgress;
        store.put_job(&job)
    });
    host.exec("INSERT INTO host_settings VALUES ('custom','fixture-setting')");
    let settings = host.settings();
    let removed = [
        "practice.db",
        "practice.db-wal",
        "practice.db-shm",
        "practice.db-journal",
    ]
    .into_iter()
    .flat_map(|name| {
        [
            host.simulator_file(name),
            host.state_file("simulator-rust", name),
        ]
    })
    .collect::<Vec<_>>();
    let kept = ["simulator-token", "practice.db.v1.bak", "practice.db.notes"]
        .map(|name| host.simulator_file(name));
    let before = host.bytes();
    let (done, plan) = host.clear(&["--plan", "--yes"]);
    assert!(done, "{plan}");
    let (result, preview) = host.confirm(false, || {});
    result.expect("cancelled");
    for text in [&plan, &preview] {
        for expected in [
            r#"Simulator environment: event="event" team="team" problem="playing" job="playing" stack="tc-playing""#,
            r#"stack="tc-creating""#,
            "bundled Simulator",
            "simulator/practice.db",
            "simulator-rust/practice.db",
            "--simulator-endpoint",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("fixture-") && !text.contains("simulator-token"));
    }
    assert_eq!(before, host.bytes());
    assert!(removed.iter().all(|path| path.exists()));
    let (result, _) = host.confirm(true, || {});
    result.expect("clear");
    assert!(removed.iter().all(|path| !path.exists()));
    for file in kept {
        assert_eq!(
            fs::read_to_string(&file).expect("kept"),
            file.file_name().unwrap().to_string_lossy()
        );
    }
    assert_eq!(host.settings(), settings);
    host.with_store(|store| {
        assert!(store.events()?.is_empty() && store.all_jobs()?.is_empty());
        assert_eq!(store.account("000000000000", None)?, account);
        assert_eq!(store.account("123456789012", None)?, other);
        Ok(())
    });
}

#[test]
fn failed_teardown_even_after_forced_archive_needs_no_running_simulator() {
    for status in [EventStatus::Teardown, EventStatus::Archived] {
        let host = Stopped::without_containers();
        let state = host.simulator_file("practice.db");
        host.add_stack("stuck");
        host.with_store(|store| {
            let mut event = store.event("event")?;
            event.status = status;
            store.put_event(&event)?;
            let mut job = store.job("stuck")?;
            job.status = JobStatus::Failed;
            job.error = Some("DeleteStack refused".into());
            store.put_job(&job)
        });
        let (done, text) = host.clear(&["--yes"]);
        assert!(done && text.contains("tc-stuck"), "{text}");
        assert!(!state.exists());
        assert_eq!(host.events(), 0);
        assert!(host.calls().is_empty());
    }
}

#[test]
fn external_simulators_keep_their_data_and_the_organizer_is_told() {
    let host = Stopped::without_containers();
    host.add_stack("elsewhere");
    host.with_store(|store| {
        let authority = tenkacloud_core::model::SimulatorAuthority {
            authority_id: "practice-server".into(),
            generation: 1,
        };
        let mut team = store.team("team")?;
        team.aws.as_mut().expect("target").simulator_authority = Some(authority.clone());
        store.put_team(&team)?;
        let mut job = store.job("elsewhere")?;
        let mut unit = tenkacloud_core::cloud::StackUnit::of(&job)?;
        unit.simulator_authority = Some(authority);
        job.unit = Some(serde_json::to_string(&unit)?);
        store.put_job(&job)
    });
    let external = host.home.path().join("practice.db");
    fs::write(&external, "external").expect("external");
    for option in ["--plan", "--yes"] {
        let (done, text) = host.clear(&[option]);
        assert!(
            done && text.contains("External Simulator record (environment retained)")
                && text.contains("tc-elsewhere")
                && text.contains("remain on their servers"),
            "{text}"
        );
        assert!(!text.contains("Remove file:") && !text.contains("Delete all environments"));
        assert!(!host.data().join("simulator").exists());
        assert_eq!(fs::read_to_string(&external).expect("kept"), "external");
    }
    assert_eq!(host.events(), 0);
}

#[test]
fn a_single_real_or_uncertain_stack_blocks_every_removal_and_identifies_its_event() {
    let host = Stopped::new();
    host.add_stack("practice");
    let state = host.simulator_file("practice.db");
    let mut other = event("Archived cloud event");
    other.event_id = "another".into();
    other.status = EventStatus::Archived;
    let mut owner = host.with_store(|store| store.team("team"));
    owner.event_id = other.event_id.clone();
    owner.team_id = "owner".into();
    owner.login_key = "different-key".into();
    host.with_store(|store| {
        store.put_event(&other)?;
        store.put_team(&owner)
    });
    let mut job = host.with_store(|store| store.job("practice"));
    job.job_id = "remote".into();
    job.team_id = owner.team_id.clone();
    job.event_id = other.event_id;
    let unit = job.unit.clone().expect("stack");
    let real = unit.replace("000000000000", "123456789012");
    for (kind, raw) in [
        ("cloud", unit.clone()),
        ("cloudformation", real.clone()),
        (
            "cloudformation",
            unit.replace(r#""000000000000""#, r#""123456789012""#),
        ),
        (
            "cloudformation",
            unit.replace("iam::000000000000", "iam::123456789012"),
        ),
        (
            "cloudformation",
            unit.replace("000000000000:stack", "123456789012:stack"),
        ),
        ("cloudformation", unit.replace("accountId", "unknown")),
        ("cloudformation", unit.replace(r#""000000000000""#, "0")),
        ("cloudformation", unit.replace("cloudformation", "cloud")),
        (
            "cloudformation",
            unit.replace(r#""outputs":"#, r#""simulatorAuthority":null,"outputs":"#),
        ),
        (
            "cloudformation",
            unit.replace(
                r#""outputs":"#,
                r#""simulatorAuthority":{"authorityId":"another","generation":1},"outputs":"#,
            ),
        ),
        (
            "cloudformation",
            unit.replace("outputs", "simulatorAuthority"),
        ),
        (
            "cloudformation",
            r#"{"accountId":"000000000000"}"#.to_owned(),
        ),
        ("cloudformation", "invalid JSON".to_owned()),
    ] {
        let account = if raw == real {
            "123456789012"
        } else {
            "000000000000"
        };
        owner.aws.as_mut().expect("target").account_id = account.into();
        job.definition = json!({ "kind": kind }).to_string().into();
        job.unit = Some(raw);
        host.with_store(|store| {
            store.put_team(&owner)?;
            store.put_job(&job)
        });
        let before = host.bytes();
        for option in ["--plan", "--yes"] {
            let (done, text) = host.clear(&[option]);
            assert!(
                !done
                    && text.contains(r#"job "remote" in event "another" ("Archived cloud event")"#),
                "{text}"
            );
            assert!(!text.contains("fixture-stack-secret"));
            assert_eq!(host.bytes(), before);
            assert!(host.calls().is_empty() && host.runtime("first").exists());
            assert_eq!(fs::read_to_string(&state).expect("kept"), "practice.db");
        }
    }
}

#[test]
fn simulator_files_must_be_private_and_still_match_the_reviewed_plan() {
    let host = Stopped::new();
    host.add_stack("practice");
    let state = host.simulator_file("practice.db");
    let (result, _) = host.confirm(true, || {
        fs::write(&state, "new contents").expect("modified");
    });
    assert!(
        result
            .expect_err("changed")
            .to_string()
            .contains("Simulator data changed")
    );
    let external = host.home.path().join("other");
    fs::write(&external, "other").expect("external");
    let sidecar = state.with_file_name("practice.db-wal");
    symlink(&external, &sidecar).expect("link");
    let before = host.bytes();
    let (done, text) = host.clear(&["--yes"]);
    assert!(!done && text.contains("Unsafe Simulator file"), "{text}");
    assert_eq!(host.bytes(), before);
    assert!(host.calls().is_empty() && state.exists());
    assert_eq!(fs::read_to_string(&external).expect("kept"), "other");
}

#[test]
fn a_link_to_another_simulators_directory_is_never_followed() {
    let host = Stopped::without_containers();
    host.add_stack("practice");
    let external = host.home.path().join("external");
    private(&external).expect("external");
    let state = external.join("practice.db");
    fs::write(&state, "keep").expect("external state");
    fs::set_permissions(&state, Permissions::from_mode(0o600)).expect("private");
    symlink(&external, host.data().join("simulator")).expect("link");
    let before = host.bytes();
    let (done, text) = host.clear(&["--yes"]);
    assert!(
        !done && text.contains("Unsafe Simulator data directory"),
        "{text}"
    );
    assert_eq!(host.bytes(), before);
    assert_eq!(fs::read_to_string(&state).expect("kept"), "keep");
}

#[test]
fn a_real_account_discovered_during_confirmation_also_stops_clear() {
    let host = Stopped::new();
    host.add_stack("practice");
    let state = host.simulator_file("practice.db");
    let (result, _) = host.confirm(true, || {
        host.with_store(|store| {
            let mut owner = store.team("team")?;
            owner.aws.as_mut().expect("target").account_id = "123456789012".into();
            store.put_team(&owner)
        });
    });
    let message = result.expect_err("refused").to_string();
    assert!(
        message.contains(r#"AWS ownership remains for job "practice" in event "event""#),
        "{message}"
    );
    assert!(state.exists() && host.runtime("first").exists());
    assert_eq!(host.events(), 1);
}

#[test]
fn a_failed_removal_keeps_history_and_a_retry_continues() {
    let host = Stopped::new();
    host.add_stack("practice");
    let state = host.simulator_file("practice.db");
    let failure = host.home.path().join("failure");
    fs::write(&failure, "").expect("failure");
    let (done, text) = host.clear(&["--yes"]);
    assert!(!done && text.contains("all event/history rows are retained"));
    assert!(
        text.contains(r#"job="first" project="tch-first"; Docker Compose down failed"#),
        "{text}"
    );
    assert!(!text.contains("sensitive-value"));
    assert!(state.exists());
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
    assert!(!state.exists());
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
    let state = host.simulator_file("practice.db");
    host.exec(
        "ALTER TABLE host_accounts ADD COLUMN protected TEXT REFERENCES host_events(id); \
         INSERT INTO host_accounts VALUES('account', '{}', 'event')",
    );
    let (done, text) = host.clear(&["--yes"]);
    assert!(
        !done && text.contains("FOREIGN KEY constraint failed"),
        "{text}"
    );
    assert!(state.exists());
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
    assert!(!state.exists());
}
