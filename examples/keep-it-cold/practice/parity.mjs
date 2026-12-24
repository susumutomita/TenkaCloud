// Readbacks are supplied by the local Simulator. This is not a leaderboard or an
// authorization boundary: a browser participant controls their own game instance.
export function practiceProgress(evidence) {
  const s = evidence ?? {};
  const revision = s.deployedRevision;
  const current =
    typeof revision === "string" &&
    /^[A-Za-z0-9_-]{1,128}$/.test(revision) &&
    s.handler?.revision === revision;
  const app =
    current &&
    s.handler.telemetryForwarded === true &&
    s.handler.inventorySearch === true;
  const storage = s.storage?.publicAccessBlocked === true;
  const permissions = s.permissions?.incidentKeyInactive === true;
  // The kitchen notice depends on the live setpoint as well as on the code.
  const kitchen =
    current &&
    s.handler.setpointC === 4 &&
    s.handler.sampleForwarded === true;
  const service =
    app &&
    storage &&
    permissions &&
    kitchen &&
    s.handler.readyForKitchenService === true;
  return {
    app,
    storage,
    permissions,
    kitchen,
    service,
  };
}

const open = { Setpoint: "4", Mode: "kitchen-service" };
const reading = (sampleC) => ({ operation: "read-temperature", sampleC });
const search = (name) => ({ operation: "search-inventory", name });
const stock = [["大間のマグロ", 12], ["Chef's special", 3], ["アイスクリーム", 8]];
const invalidReadings = [
  { operation: "read-temperature" },
  reading(-1), reading(9), reading(4.5), reading("4"), reading(null),
];
const invalidSearches = [
  { operation: "search-inventory" }, search(""), search("a".repeat(81)), search(1),
];

function chooseSamples(random) {
  const first = 1 + Math.floor(random() * 7);
  const step = 1 + Math.floor(random() * 6);
  return [first, 1 + ((first - 1 + step) % 7)];
}

const forwards = ({ outcome }, sample) =>
  outcome?.ok === true && outcome.setpointC === 4 && outcome.simulatedSampleC === sample;
const refuses = ({ outcome }) =>
  outcome?.ok === false && outcome.readyForKitchenService !== true &&
  !Object.hasOwn(outcome, "simulatedSampleC") && !Object.hasOwn(outcome, "item");

/**
 * Grade the deployed code by what it does, never by its text. Every rule here is
 * written at the top of guest/seed/controller.py, so another safe implementation
 * passes the same checks. One case uses the live settings: that is the kitchen notice.
 */
export async function assessRecoveryHandler(snapshot, run, random = Math.random) {
  const [liveSample, otherSample] = chooseSamples(random);
  const samples = [0, liveSample, otherSample, 8];
  const cases = [];
  const add = (event, settings) => cases.push({ event, ...settings }) - 1;
  const live = add(reading(liveSample));
  const valid = samples.map((sample) => add(reading(sample), open));
  const maintenance = add(reading(otherSample), { ...open, Mode: "maintenance" });
  const warm = add(reading(otherSample), { ...open, Setpoint: "70" });
  const badReadings = [...invalidReadings, { operation: "unknown" }].map((event) => add(event, open));
  const known = stock.map(([name]) => add(search(name), open));
  // Part of a real name must not match either.
  const absent = ["大間", `在庫にない品 ${liveSample}${otherSample}`].map((name) => add(search(name), open));
  const badSearches = invalidSearches.map((event) => add(event, open));

  const { revision, results } = await run(snapshot, cases);
  if (revision !== snapshot.RevisionId) throw new Error("Revision changed");
  if (results?.length !== cases.length) throw new Error("Incomplete recovery check");
  const result = (index) => results[index];

  return {
    revision,
    outcome: result(live).outcome,
    sampleForwarded: forwards(result(live), liveSample),
    readyForKitchenService: result(live).outcome?.readyForKitchenService === true,
    telemetryForwarded:
      samples.every((sample, i) => forwards(result(valid[i]), sample) &&
        result(valid[i]).outcome.readyForKitchenService === true) &&
      forwards(result(maintenance), otherSample) &&
      result(maintenance).outcome.readyForKitchenService !== true &&
      refuses(result(warm)) &&
      badReadings.every((index) => refuses(result(index))),
    inventorySearch:
      stock.every(([name, quantity], i) => {
        const { outcome } = result(known[i]);
        return outcome?.ok === true && outcome.item?.name === name && outcome.item.quantity === quantity;
      }) &&
      absent.every((index) => result(index).outcome?.ok === true && result(index).outcome.item === null) &&
      badSearches.every((index) => refuses(result(index))),
  };
}

function timeout(snapshot, cases, handlerMs) {
  const message = `Task timed out after ${(handlerMs / 1000).toFixed(2)} seconds`;
  return {
    revision: snapshot.RevisionId,
    results: cases.map(() => ({ error: { type: "Sandbox.Timedout", message }, log: "" })),
  };
}

/**
 * Each check owns a Worker, so a retry cannot reuse another attempt's state.
 * Loading the runtime has its own deadline: missing it says nothing about the
 * code. Once the code is running, exceeding the time limit is its own failure.
 */
export function createRecoveryRunner({
  signal, WorkerClass = globalThis.Worker, startupMs = 30_000, handlerMs = 10_000,
} = {}) {
  return function runHandler(snapshot, cases) {
    return new Promise((resolve, reject) => {
      signal?.throwIfAborted();
      let settled = false;
      const worker = new WorkerClass(new URL("recovery-worker.mjs", import.meta.url), { type: "module" });
      const finish = (callback, value) => {
        if (settled) return;
        settled = true;
        clearTimeout(deadline);
        signal?.removeEventListener("abort", abort);
        worker.onmessage = null;
        worker.onerror = null;
        worker.onmessageerror = null;
        worker.terminate();
        callback(value);
      };
      const fail = (message) => finish(reject, new Error(message));
      const abort = () => finish(reject, signal.reason);
      const timedOut = () => finish(resolve, timeout(snapshot, cases, handlerMs));
      let deadline = setTimeout(() => fail("Recovery evaluator did not respond"), startupMs);
      signal?.addEventListener("abort", abort, { once: true });
      if (signal?.aborted) { abort(); return; }
      worker.onmessage = ({ data }) => {
        if (data?.started) {
          clearTimeout(deadline);
          deadline = setTimeout(timedOut, handlerMs);
        } else if (data?.result == null) {
          fail("The evaluator could not verify the saved change");
        } else {
          finish(resolve, data.result);
        }
      };
      worker.onerror = () => fail("Recovery evaluator is unavailable");
      worker.onmessageerror = () => fail("Recovery evaluator returned an unreadable response");
      try {
        worker.postMessage({ snapshot, cases });
      } catch (error) {
        finish(reject, error);
      }
    });
  };
}

async function readOrNull(read) {
  try {
    return await read();
  } catch {
    return null;
  }
}

export async function readVerifiedRecovery(readSnapshot, readDefense, run) {
  let latest;
  for (let attempt = 0; attempt < 2; attempt++) {
    const snapshot = await readOrNull(readSnapshot);
    const proof = snapshot === null ? null : await readOrNull(() => assessRecoveryHandler(snapshot, run));
    // Always read policy state, even if the separate Lambda runtime cannot
    // answer. Read after invocation so completed saves are not hidden.
    const defense = (await readOrNull(readDefense)) ?? {};
    const current = await readOrNull(readSnapshot);
    latest = { current, proof: null, defense };
    if (!snapshot || !current) return latest;
    if (snapshot.RevisionId !== current.RevisionId || snapshot.Setpoint !== current.Setpoint ||
        snapshot.Mode !== current.Mode) continue;
    return { current, proof, defense };
  }
  return latest;
}

export function practiceVerdict({ current, proof, defense }) {
  const sample = proof?.sampleForwarded ? proof.outcome.simulatedSampleC : undefined;
  const state = practiceProgress({
    ...defense,
    deployedRevision: current?.RevisionId,
    handler: proof && { ...proof, setpointC: proof.outcome?.setpointC },
  });
  const known = {
    app: Boolean(current && proof),
    storage: typeof defense.storage?.publicAccessBlocked === "boolean",
    permissions: typeof defense.permissions?.incidentKeyInactive === "boolean",
  };
  const progress = {
    app: known.app ? state.app : null,
    storage: known.storage ? state.storage : null,
    permissions: known.permissions ? state.permissions : null,
    kitchen: known.app ? state.kitchen : null,
    service: known.app && known.storage && known.permissions ? state.service : null,
  };
  return {
    progress,
    revision: current?.RevisionId ?? null,
    // Which part of the running code behaves as specified, and whether the
    // kitchen is open. Null where nothing could be observed.
    detail: {
      telemetry: known.app ? proof.telemetryForwarded === true : null,
      inventory: known.app ? proof.inventorySearch === true : null,
      open: known.app ? proof.readyForKitchenService === true : null,
    },
    target: current?.Setpoint === "4" || current?.Setpoint === "70" ? Number(current.Setpoint) : null,
    sample,
  };
}
