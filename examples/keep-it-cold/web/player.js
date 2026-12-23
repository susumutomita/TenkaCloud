import { advance } from "./engine.js";
import { freshFood, menuFor } from "./menu.js";

export const SOURCE_FILE = "app/query.js";
export const originalSource = [
  "function searchStock(db, name) {",
  "  // 検索語をそのままSQLの一部にしている",
  "  return db.all(legacySql(name));",
  "}",
].join("\n");
export function starterSource(language) {
  return language === "en"
    ? originalSource.replace(
        "// 検索語をそのままSQLの一部にしている",
        "// The search term is included directly in the SQL.",
      )
    : originalSource;
}
export const patchedSource = [
  "function searchStock(db, name) {",
  "  return db.all(",
  '    "SELECT name FROM stock WHERE name = ?",',
  "    [name]",
  "  );",
  "}",
].join("\n");

// The editor contains a fixed exercise, not a JavaScript or SQL runtime.
export function sourceMode(source) {
  if (source.length > 1024) return null;
  const text = source
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("//"))
    .join("\n");
  const signature = "function searchStock(db, name) {";
  if (!text.startsWith(signature) || !text.endsWith("}")) return null;
  const body = text.slice(signature.length, -1).trim();
  if (body === "return db.all(legacySql(name));") return "legacy";
  if (/^return db\.all\(\s*"SELECT name FROM stock WHERE name = \?",\s*\[name\]\s*\);$/.test(body))
    return "bound-parameters";
  return null;
}
export function advanceGame(state, action) {
  const next = advanceUnchecked(state, action);
  if (action !== "check" || state.phase !== "running") return next;
  const count = (state.checkResult?.count ?? 0) + 1;
  return { ...next, checkResult: { count, ok: next.verified, reason: next.incident.title } };
}
function advanceUnchecked(state, action) {
  if (action === "start") {
    const menu = menuFor({ twoRounds: true });
    return {
      ...advance(state, "start"),
      twoRounds: true,
      food: freshFood(menu),
      stock: menu.reduce((sum, item) => sum + item.stock, 0),
      opsDue: null,
      localReset: false,
      bucketPrivate: false,
      exposedKeyDisabled: false,
      lambdaDrift: false,
    };
  }
  if (state.phase !== "running") return advance(state, action);
  const second = state.checkpoints.some((x) => x.stage === "automation");
  if (action === "bucket-private") {
    if (!second || state.bucketPrivate) return state;
    return { ...state, bucketPrivate: true, verified: false, stable: 0 };
  }
  if (action === "ops-fix") {
    if (!second || state.exposedKeyDisabled) return state;
    return { ...state, exposedKeyDisabled: true, automation: false, verified: false, stable: 0 };
  }
  if (
    action === "check" &&
    (!state.bucketPrivate || !state.exposedKeyDisabled || state.lambdaDrift)
  ) {
    const title = checkBlocker(state, second);
    return { ...state, verified: false, stable: 0, incident: { title, kind: "bad" } };
  }
  if (action === "app-fix" && state.appPolicy === "restricted" && state.lambdaDrift) {
    return { ...state, lambdaDrift: false, verified: false, stable: 0 };
  }
  return observedAction(state, action);
}
// Before the second incident nobody has seen the S3 findings yet, so naming it would spoil the round.
function checkBlocker(state, second) {
  if (!second) return "まだ途中です。上の「次にやること」に沿って対処を続けてください。";
  // The S3 control stays locked until the exposed key is off, so name the key first.
  if (!state.exposedKeyDisabled) return "流出したIAMアクセスキーを無効化してください。";
  if (!state.bucketPrivate) return "S3の公開を止めてください。";
  return "Lambdaはまだ修正前の版です。修正版を反映してください。";
}
function observedAction(state, action) {
  const next = advance(state, action);
  if (action === "tick" && newDrift(state, next)) {
    return { ...next, lambdaDrift: true };
  }
  if (action === "local-cool" && next !== state && next.target === 4)
    return { ...next, localReset: true };
  return next;
}

function newDrift(state, next) {
  const latest = next.checkpoints.at(-1);
  return (
    next.checkpoints.length > state.checkpoints.length &&
    latest.stage === "automation" &&
    !latest.blocked
  );
}
