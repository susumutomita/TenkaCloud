//! A small Battle from its catalog directory to a played match.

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
use tenkacloud_core::error::Result;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::Problem;

const PLUGIN: &str = r#"
import { defineCoordinationPlugin } from "@tenkacloud/coordination-plugin-sdk";
import * as rules from "../game";
import start, { type State } from "../game/state.ts";
import type { Unused } from "../game/missing.ts";

const { validateOp } = rules;
export default defineCoordinationPlugin<State, { kind: string }, unknown>({
  initialState: (context: { teamIds: string[]; matchSecret: string }) => start(context),
  validateOp,
  applyOp: rules.applyOp,
  projectForTeam: (state: State, me: string) => ({ me, ...rules.view(state) }),
  teamScores: ({ scores }: State) => scores,
});
"#;

/// `index.ts` and `state.ts` import each other, and both use the name `limit` for something else.
const INDEX: &str = r#"
import { createHmac, createHash as hash } from "node:crypto";
import start, { limit as most, phase, rename as again } from "./state.ts";
export * from "./view.ts";
export { most };
export { limit as stateLimit } from "./state.ts";

enum Kind { Point = "point", Rename = "rename" }
class Counter { static made = 0; readonly value: number; constructor(value: number) { this.value = value; Counter.made++; } }
export let limit = 1;
export const raise = () => { limit += 1; };
export function validateOp(state: ReturnType<typeof start>, team: string, op: { kind: Kind }) {
  if (state.scores[team]! >= most) return { ok: false, error: `limit ${most}` } as const;
  return op.kind === Kind.Point || op.kind === Kind.Rename ? { ok: true } : { ok: false, error: "unknown" };
}
export function applyOp(state: ReturnType<typeof start>, team: string, op: { kind: Kind }) {
  if (op.kind === Kind.Rename) { again(); return { ...state, phase }; }
  raise();
  const { [team]: score = 0 } = state.scores;
  const next = { ...state, limit, scores: { ...state.scores, [team]: new Counter(score + 1).value } };
  ({ limit } = { limit: 1 });
  return next;
}
export const proof = (secret: string) => createHmac("sha256", secret).update("a").update(hash("sha256").update("b").digest("hex")).digest("hex");
"#;

const STATE: &str = r#"
import { proof } from "./index.ts";
export const limit = 3;
export let phase: "first" | "second" = "first";
export function rename() { phase = "second"; }
export interface State { limit: number; proof: string; phase: string; scores: Record<string, number> }
export default function (context: { teamIds: string[]; matchSecret: string }): State {
  return { limit, phase, proof: proof(context.matchSecret), scores: Object.fromEntries(context.teamIds.map((id) => [id, 0])) };
}
"#;

const VIEW: &str = r#"
import { limit, stateLimit } from "./index.ts";
export const view = (state: { phase: string; scores: object }) => ({ limit, stateLimit, phase: state.phase, scores: state.scores });
"#;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join("problems/battles/crypto-battle").join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    fs::write(path, text).expect("source");
}

/// The Battle above, with `replaced` in place of the files it names.
fn catalog(replaced: &[(&str, &str)]) -> (TempDir, Result<Vec<Problem>>) {
    let directory = tempfile::tempdir().expect("directory");
    let metadata = json!({
        "id": "crypto-battle", "name": "Small Battle", "category": "Battle", "status": "ready",
        "interTeamCoordination": { "plugin": "coordination/plugin.ts" },
    });
    write(directory.path(), "metadata.json", &metadata.to_string());
    let files = [
        ("coordination/plugin.ts", PLUGIN),
        ("game/index.ts", INDEX),
        ("game/state.ts", STATE),
        ("game/view.ts", VIEW),
    ];
    for (file, text) in files.iter().chain(replaced) {
        write(directory.path(), file, text);
    }
    let snapshot = Snapshot {
        revision: Revision::Local(LocalRevision {
            path: "catalog".into(),
            commit: "0".repeat(40),
            digest: "0".repeat(64),
            problems_root: ".".into(),
        }),
        directory: directory.path().into(),
        problem_root: directory.path().join("problems"),
    };
    let problems = coordination_catalog(&[snapshot]);
    (directory, problems)
}

fn refusal(replaced: &[(&str, &str)]) -> String {
    catalog(replaced).1.expect_err("refused").to_string()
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
fn a_reviewed_battle_is_bundled_and_played() {
    let (_directory, problems) = catalog(&[]);
    let problems = problems.expect("catalog");
    let [problem] = problems.as_slice() else {
        panic!("one Battle")
    };
    assert_eq!(problem.name, "Small Battle");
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
    // HMAC-SHA-256 under "secret" of "a" and the hexadecimal SHA-256 of "b".
    assert_eq!(
        game.state["proof"],
        "f7d42a0ea2c081a7d9e7eef0e30b6d16a6c4bdbd2554b631f5db88b9193929ce"
    );
    let clock = MatchClock {
        elapsed_ms: 0,
        duration_ms: None,
    };
    let mut play = |team: &str, kind: &str| {
        let operation = json!({ "kind": kind });
        let result = transition(&*plugin, &game, &teams, &clock, Some((team, &operation)));
        let result = result.expect("transition");
        game = result.next;
        let scored = result.deltas.into_iter().filter(|(_, delta)| *delta != 0.0);
        (scored.collect(), result.rejection)
    };
    let point = |team: &str| (vec![(team.to_owned(), 1.0)], None);
    assert_eq!(play("a", "point"), point("a"));
    assert_eq!(play("b", "point"), point("b"));
    assert_eq!(play("a", "point"), point("a"));
    assert_eq!(play("a", "cheat"), (vec![], Some("unknown".into())));
    assert_eq!(play("a", "point"), point("a"));
    assert_eq!(play("a", "point"), (vec![], Some("limit 3".into())));
    assert_eq!(play("b", "rename"), (vec![], None));
    let view = plugin.project_for_team(&game.state, "b").expect("view");
    let scores = json!({ "a": 3, "b": 1 });
    assert_eq!(
        view,
        json!({ "me": "b", "limit": 1, "stateLimit": 3, "phase": "second", "scores": scores })
    );
}

/// Authors also test their plugins with these, outside the host.
#[test]
fn a_plugin_uses_the_functions_of_its_contract() {
    let plugin = r#"
import { defineCoordinationPlugin, dispatchOp, isPrivateCoordinationOutputKey, runTick, safeProjectForTeam } from "@tenkacloud/coordination-plugin-sdk";
const still = {
  initialState: () => ({ sum: 0 }),
  validateOp: (_: unknown, team: string) => team === "a" ? { ok: true } : { ok: false, error: "not a" },
  applyOp: (state: { sum: number }, _: string, op: number) => ({ sum: state.sum + op }),
  projectForTeam: (state: { sum: number }) => { if (state.sum > 1) throw new Error("broken"); return state; },
};
const moving = { ...still, tick: (state: { sum: number }, now: number, timing?: { matchDurationMs?: number }) => ({ sum: state.sum + now, timing }) };
const state = { sum: 1 };
export default defineCoordinationPlugin({ ...still, initialState: () => ({
  accepted: dispatchOp(still, state, "a", 2),
  refused: dispatchOp(still, state, "b", 2),
  unmoved: runTick(still, state, 5) === state,
  moved: runTick(moving, state, 5, { matchDurationMs: 9 }),
  shown: safeProjectForTeam(still, state, "a", "nothing"),
  hidden: safeProjectForTeam(still, { sum: 2 }, "a", "nothing"),
  secret: ["CoordinationPrivateKey", "target.CoordinationPrivateKey", "CoordinationUrl"].map(isPrivateCoordinationOutputKey),
}) });
"#;
    let (_directory, problems) = catalog(&[("coordination/plugin.ts", plugin)]);
    let definition = &problems.expect("catalog")[0].definition;
    let plugin = BundleLoader::new().load(definition).expect("plugin");
    let state = plugin.initial_state(&json!({})).expect("initial state");
    let expected = json!({
        "accepted": { "ok": true, "state": { "sum": 3 } },
        "refused": { "ok": false, "error": "not a" },
        "unmoved": true,
        "moved": { "sum": 6, "timing": { "matchDurationMs": 9 } },
        "shown": { "sum": 1 },
        "hidden": "nothing",
        "secret": [true, true, false],
    });
    assert_eq!(state, expected);
}

#[test]
fn a_plugin_reaches_only_reviewed_modules_of_its_catalog() {
    let importing = |request: &str| {
        let plugin = format!("import x from \"{request}\";\nexport default {{ x }};");
        refusal(&[("coordination/plugin.ts", &plugin)])
    };
    for request in ["node:fs", "crypto", "react", "/etc/passwd"] {
        let expected = format!("Unsupported local coordination import: {request}");
        assert_eq!(importing(request), expected);
    }
    assert!(importing("./missing.ts").starts_with("Coordination module was not found: "));
    let refused = importing("../../../../../../../../../../etc/hostname");
    assert!(
        refused.starts_with("Coordination module leaves its catalog: "),
        "{refused}"
    );
    let plugin = |text: &str| refusal(&[("coordination/plugin.ts", text)]);
    assert_eq!(
        plugin("export default { load: () => import('./x.ts') };"),
        "Unsupported local coordination import: import() in battles/crypto-battle/coordination/plugin.ts"
    );
    assert_eq!(
        plugin("export default { fs: require('node:fs') };"),
        "Coordination module battles/crypto-battle/coordination/plugin.ts uses require, which only CommonJS modules have."
    );
    assert_eq!(
        plugin("import { nothing } from '../game';\nexport default { nothing };"),
        "Coordination module battles/crypto-battle/coordination/plugin.ts imports nothing, which battles/crypto-battle/game/index.ts does not export."
    );
    assert_eq!(
        plugin("export const x = 1;"),
        "Invalid coordination plugin."
    );
    assert!(plugin("export default {").contains("coordination/plugin.ts is invalid: "));
}

#[test]
fn metadata_must_name_the_reviewed_battle() {
    let metadata = r#"{"id":"other","name":"Other","category":"Battle"}"#;
    assert_eq!(
        refusal(&[("metadata.json", metadata)]),
        "Invalid reviewed coordination identity: crypto-battle"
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
