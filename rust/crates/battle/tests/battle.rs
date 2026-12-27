//! The sample Battle, from its catalog to a played match, and the engine that runs its rules.

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tenkacloud_battle::{BundleLoader, Limits, coordination_catalog};
use tenkacloud_catalog::{LocalRevision, Revision, Snapshot};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::PluginLoader;
use tenkacloud_core::coordination::{LocalMatch, MatchClock, transition};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{LeftOut, Problem};

const DUEL: &str = "battles/sample-duel";

/// The sample Battle, changed by `edit`. Its source may run code here if `code`.
fn catalog(code: bool, edit: impl Fn(&Path)) -> (TempDir, Vec<Problem>, Vec<LeftOut>) {
    let directory = tempfile::tempdir().expect("directory");
    let problem = directory.path().join(DUEL);
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
    for file in ["metadata.json", "coordination/plugin.js"] {
        let target = problem.join(file);
        fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        fs::copy(sample.join(DUEL).join(file), target).expect("sample");
    }
    edit(&problem);
    let snapshot = Snapshot {
        revision: Revision::Local(LocalRevision {
            path: "catalog".into(),
            commit: "0".repeat(40),
            digest: "0".repeat(64),
            problems_root: ".".into(),
            code,
        }),
        directory: directory.path().into(),
        problem_root: directory.path().into(),
    };
    let (problems, left_out) = coordination_catalog(&[snapshot]).expect("catalog");
    (directory, problems, left_out)
}

fn left_out(code: bool, edit: impl Fn(&Path)) -> String {
    let (_directory, problems, left_out) = catalog(code, edit);
    assert!(problems.is_empty());
    left_out.iter().map(ToString::to_string).collect()
}

/// A plugin whose operation `run` evaluates `body` and shows what it returns.
fn script(body: &str, limits: Limits) -> Rc<dyn HostPlugin> {
    let bundle = format!(
        "exports.default = {{ initialState: () => ({{ value: null }}), validateOp: () => ({{ ok: true }}), \
         applyOp: (state, team, op) => op.kind === 'run' ? {{ value: (() => {{ {body} }})() }} : state, \
         projectForTeam: (state) => state }};"
    );
    let definition =
        json!({ "kind": "coordination", "digest": sha256_hex(&bundle), "bundle": bundle });
    let loader = BundleLoader::with_limits(limits);
    loader.load(&definition.to_string().into()).expect("plugin")
}

fn answer(body: &str) -> std::result::Result<Value, String> {
    let operation = json!({ "kind": "run" });
    let result = script(body, Limits::default()).dispatch(&json!({}), "a", &operation);
    let state = result.map_err(|error| error.to_string())?;
    Ok(state.expect("accepted")["value"].take())
}

#[test]
fn a_battle_is_played_from_its_catalog() {
    let (_directory, problems, _) = catalog(true, |_| ());
    let [problem] = problems.as_slice() else {
        panic!("one Battle")
    };
    assert_eq!(problem.name, "見本の対戦");
    let definition: Value = serde_json::from_str(&problem.definition).expect("definition");
    let bundle = definition["bundle"].as_str().expect("bundle");
    assert_eq!(definition["digest"], sha256_hex(bundle));

    let loader = BundleLoader::new();
    let plugin = loader.load(&problem.definition).expect("plugin");
    let teams = ["a".to_owned(), "b".to_owned()];
    let context = json!({ "eventId": "e", "teamIds": teams, "matchSecret": "secret" });
    let mut game = LocalMatch {
        state: plugin.initial_state(&context).expect("initial state"),
        state_schema_version: None,
        match_secret: "secret".into(),
        version: 0,
        scores: teams.iter().map(|team| (team.clone(), 0.into())).collect(),
        ticked_at: None,
    };
    let mut play = |elapsed_ms: i64, team: &str, operation: Value| {
        let clock = MatchClock {
            elapsed_ms,
            duration_ms: None,
        };
        let result = transition(&*plugin, &game, &teams, &clock, Some((team, &operation)));
        let result = result.expect("transition");
        game = result.next;
        let scored = result.deltas.into_iter().filter(|(_, delta)| *delta != 0.0);
        (scored.collect::<Vec<_>>(), result.rejection)
    };
    let refused = |reason: &str| (vec![], Some(reason.to_owned()));
    // The first characters of the SHA-256 of "secret 0" and "secret 1".
    let coins = ["6b85ef3dff7b", "5485cb5d0398"];
    let take = |index: usize| json!({ "kind": "take", "coin": coins[index] });
    assert_eq!(play(0, "a", json!({ "kind": "ready" })), (vec![], None));
    assert_eq!(play(500, "a", take(0)), refused("no_such_coin"));
    assert_eq!(play(1_000, "b", json!({ "kind": "ready" })), (vec![], None));
    let points = |team: &str| (vec![(team.to_owned(), 10.0)], None);
    assert_eq!(play(1_500, "a", take(0)), points("a"));
    assert_eq!(play(1_500, "a", take(0)), refused("already_taken"));
    assert_eq!(play(1_500, "b", take(1)), refused("no_such_coin"));
    // The clock of the match brings the next one.
    assert_eq!(play(2_000, "b", take(1)), points("b"));
    let view = plugin.project_for_team(&game.state, "b").expect("view");
    let coins = json!([{ "id": coins[0], "mine": false }, { "id": coins[1], "mine": true }]);
    let expected = json!({ "phase": "playing", "points": 10, "coins": coins });
    assert_eq!(view, expected);
}

#[test]
fn a_battle_that_cannot_be_played_is_left_out_with_a_reason() {
    let reason = left_out(false, |_| ());
    assert!(
        reason.starts_with("Not offered: sample-duel, because "),
        "{reason}"
    );
    assert!(reason.contains("\"code\": true"), "{reason}");
    let reason = left_out(true, |problem| {
        fs::remove_file(problem.join("coordination/plugin.js")).expect("removed");
    });
    assert!(reason.contains("coordination/plugin.js"), "{reason}");
    // It would load in the function that a Worker puts around it, and run outside of the match.
    for broken in [
        "}); (function () {",
        "export default {};",
        "module.exports = {};",
    ] {
        let reason = left_out(true, |problem| {
            fs::write(problem.join("coordination/plugin.js"), broken).expect("written");
        });
        assert!(reason.contains("its rules do not load: "), "{reason}");
    }
    let reason = left_out(true, |problem| {
        let path = problem.join("metadata.json");
        let metadata = fs::read_to_string(&path).expect("metadata");
        let other = metadata.replace("\"id\": \"sample-duel\"", "\"id\": \"other\"");
        fs::write(path, other).expect("metadata");
    });
    assert!(
        reason.contains("its id is not the name of its directory"),
        "{reason}"
    );
}

#[test]
fn a_changed_bundle_is_refused() {
    let changed = json!({ "kind": "coordination", "bundle": "x", "digest": sha256_hex("y") });
    let result = BundleLoader::new().load(&changed.to_string().into());
    let error = result.err().expect("refused").to_string();
    assert_eq!(error, "Invalid pinned coordination bundle.");
}

#[test]
fn the_engine_answers_like_node_or_not_at_all() {
    assert_eq!(
        answer("return typeof process + typeof fetch + typeof setTimeout").as_ref(),
        Ok(&json!("undefinedundefinedundefined"))
    );
    // A Worker runs the rules in strict mode, whether they ask for it or not.
    assert_eq!(
        answer("return typeof (function () { return this; })()"),
        Ok(json!("undefined"))
    );
    assert_eq!(
        answer("return ['b', 'a', 'B', 'é', '-', '1'].sort((x, y) => x.localeCompare(y))"),
        Ok(json!(["-", "1", "a", "b", "B", "é"]))
    );
    assert_eq!(
        answer(
            "const x = { a: [1, { b: undefined }] }; const y = structuredClone(x); y.a.push(2); return [x.a.length, 'b' in y.a[1]]"
        ),
        Ok(json!([2, true]))
    );
    assert_eq!(
        answer("return [1e21, 0.1 + 0.2, -0, 1 / 0, 5e-324]"),
        Ok(serde_json::from_str("[1e21,0.30000000000000004,0,null,5e-324]").expect("numbers"))
    );
    for (body, message) in [
        (
            "return require('node:fs')",
            "Unsupported local coordination import: node:fs",
        ),
        (
            "return require('node:crypto').randomBytes(8)",
            "node:crypto randomBytes is not available to a Battle plugin.",
        ),
        (
            "return Buffer.from('a')",
            "Buffer.from is not available to a Battle plugin.",
        ),
        (
            "return (1).toLocaleString()",
            "Number.toLocaleString is not available to a Battle plugin.",
        ),
        ("throw new Error('unknown_team')", "unknown_team"),
    ] {
        assert_eq!(answer(body), Err(message.into()));
    }
}

#[test]
fn a_plugin_that_exceeds_its_limits_fails_alone_and_answers_again() {
    let limits = Limits {
        memory_bytes: 16 * 1024 * 1024,
        call: Duration::from_millis(300),
        ..Limits::default()
    };
    let cases = [
        (
            "for (;;);",
            "Coordination plugin did not answer within 300 ms.",
        ),
        (
            "const all = []; for (;;) all.push('x'.repeat(1 << 20) + all.length);",
            "out of memory",
        ),
        (
            "const f = () => f() + 1; return f();",
            "Maximum call stack size exceeded",
        ),
    ];
    for (body, message) in cases {
        let plugin = script(body, limits);
        let error = plugin.dispatch(&json!({}), "a", &json!({ "kind": "run" }));
        assert_eq!(error.expect_err("failed").to_string(), message);
        let state = plugin.dispatch(&json!({ "value": 1 }), "a", &json!({ "kind": "wait" }));
        assert_eq!(state.expect("answer"), Ok(json!({ "value": 1 })));
    }
}
