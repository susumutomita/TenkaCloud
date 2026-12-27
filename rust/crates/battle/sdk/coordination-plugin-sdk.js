/**
 * `@tenkacloud/coordination-plugin-sdk`: what a Battle plugin may import from the host.
 *
 * A problem brings its own state machine, and the host runs it with one state for each event.
 * Every hook is a pure function without side effects; storage and delivery belong to the host. The
 * host joins this file with the plugin into one script (`../src/bundle.rs`) and calls the hooks
 * from `../src/engine.js`. The types for authors are with the Battles of the problem catalog, in
 * `coordination/coordination-plugin-sdk.d.ts`.
 *
 * - `eventId` and `teamIds` are routing keys that participants see. Derive what has to stay hidden
 *   from `matchSecret`, never from these.
 * - `timing` is absent while no end is scheduled, and an organizer can move the end during a match.
 *   Read `timing?.matchDurationMs` on every `tick`; do not decide by whether `timing` is there.
 * - A match ends with one last `tick` where `eventNowMs === timing.matchDurationMs`, possibly later
 *   than that moment. It may be evaluated again after a conflict, and is stored once.
 * - Raise `stateSchemaVersion` whenever the form of the state changes. From 2 on `migrateState` is
 *   required. When it throws, the stored state stays as it is.
 * - `teamScores` returns absolute scores, not differences.
 */

/** Outputs for the server alone, also those of a stack inside of a composite problem. */
export function isPrivateCoordinationOutputKey(key) {
  return key.split(".").some((part) => part.startsWith("CoordinationPrivate"));
}

/** Applies an operation that the plugin allows. A refused one leaves the state as it is. */
export function dispatchOp(plugin, state, teamId, op) {
  const verdict = plugin.validateOp(state, teamId, op);
  if (!verdict.ok) return { ok: false, error: verdict.error };
  return { ok: true, state: plugin.applyOp(state, teamId, op) };
}

/** Lets time pass for a plugin that has a `tick`. */
export function runTick(plugin, state, eventNowMs, timing) {
  return plugin.tick ? plugin.tick(state, eventNowMs, timing) : state;
}

/** Returns the plugin as it is. In TypeScript its types follow from here. */
export function defineCoordinationPlugin(plugin) {
  return plugin;
}

/** What a team sees, or `fallback` when the plugin throws. It must not tell about other teams. */
export function safeProjectForTeam(plugin, state, teamId, fallback) {
  try {
    return plugin.projectForTeam(state, teamId);
  } catch {
    return fallback;
  }
}
