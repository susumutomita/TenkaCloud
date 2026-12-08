import { advance } from "./engine.js";

export const SOURCE_FILE = "app/query.js";
const PREFIX = "export const queryMode = ";
export const originalSource = PREFIX + '"legacy";\n';
export const patchedSource = PREFIX + '"bound-parameters";\n';
export function sourceMode(source) {
  const matched = /^export const queryMode = "(legacy|bound-parameters)";$/.exec(source.trim());
  return matched?.[1] ?? null;
}
export function advanceGame(state, action) {
  if (action === "start")
    return {
      ...advance(state, "start"),
      twoRounds: true,
      opsDue: null,
      localReset: false,
      bucketPrivate: false,
      lambdaDrift: false,
    };
  if (state.phase !== "running") return advance(state, action);
  const second = state.checkpoints.some((x) => x.stage === "automation");
  if (action === "bucket-private") {
    if (!second || state.bucketPrivate) return state;
    return { ...state, bucketPrivate: true, verified: false, stable: 0 };
  }
  if (action === "ops-fix" && !second) return state;
  if (action === "check" && (!state.bucketPrivate || state.lambdaDrift)) {
    const title = state.lambdaDrift
      ? "Lambdaの実行版がまだ書き換わっています。修正版を再反映してください。"
      : "公開S3バケットを閉じてから確認してください。";
    return { ...state, verified: false, stable: 0, incident: { title, kind: "bad" } };
  }
  if (action === "app-fix" && state.appPolicy === "restricted" && state.lambdaDrift) {
    return { ...state, lambdaDrift: false, verified: false, stable: 0 };
  }
  return observedAction(state, action);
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
