import assert from "node:assert/strict";
import test from "node:test";
import { roundSummary } from "../web/outcome.js";
import {
  assessRecoveryHandler, createRecoveryRunner, practiceProgress, practiceVerdict, readVerifiedRecovery,
} from "./parity.mjs";
import { runCases, safeHandler } from "./recovery-handler.fixture.mjs";

function recovered() {
  return {
    deployedRevision: "rev2",
    handler: {
      revision: "rev2",
      telemetryForwarded: true,
      inventorySearch: true,
      setpointC: 4,
      sampleForwarded: true,
      readyForKitchenService: true,
    },
    storage: { publicAccessBlocked: true },
    permissions: { incidentKeyInactive: true },
  };
}

test("a cold reading and maintenance change are not proof of the other repairs", () => {
  const proof = recovered();
  delete proof.storage;
  delete proof.permissions;
  assert.deepEqual(practiceProgress(proof), {
    app: true,
    storage: false,
    permissions: false,
    kitchen: true,
    service: false,
  });
});

test("checks all required repair readbacks, current Lambda revision and live service", () => {
  assert.deepEqual(practiceProgress(recovered()), {
    app: true,
    storage: true,
    permissions: true,
    kitchen: true,
    service: true,
  });
  for (const mutate of [
    (p) => { p.handler.revision = "rev1"; },
    (p) => { delete p.handler.revision; delete p.deployedRevision; },
    (p) => { p.handler.readyForKitchenService = false; },
    (p) => { p.handler.sampleForwarded = false; },
    (p) => { p.handler.telemetryForwarded = false; },
    (p) => { p.handler.setpointC = 70; },
    (p) => { p.handler.inventorySearch = false; },
    (p) => { p.permissions.incidentKeyInactive = false; },
    (p) => { p.permissions = { emergencyGrantActive: false }; },
    (p) => { p.storage.publicAccessBlocked = false; },
  ]) {
    const candidate = recovered();
    mutate(candidate);
    assert.equal(practiceProgress(candidate).service, false);
  }
});

const closed = { RevisionId: "r1", Setpoint: "4", Mode: "maintenance" };
const reopened = { ...closed, Mode: "kitchen-service" };

test("any implementation with the documented behavior passes, before and after reopening", async () => {
  const during = await assessRecoveryHandler(closed, runCases());
  assert.equal(during.telemetryForwarded, true);
  assert.equal(during.inventorySearch, true);
  assert.equal(during.sampleForwarded, true);
  assert.equal(during.readyForKitchenService, false);
  const after = await assessRecoveryHandler(reopened, runCases());
  assert.equal(after.readyForKitchenService, true);
  // The code is graded under fixed settings, so a warm fridge does not blame it.
  const warm = await assessRecoveryHandler({ ...reopened, Setpoint: "70" }, runCases());
  assert.equal(warm.telemetryForwarded, true);
  assert.equal(warm.inventorySearch, true);
  assert.equal(warm.sampleForwarded, false);
});

test("a success text or a partly working handler does not pass", async () => {
  const change = (when, result) => (event, settings) =>
    when(event, settings) ? result(event, settings) : safeHandler(event, settings);
  const reading = (event) => event.operation === "read-temperature";
  const searching = (event) => event.operation === "search-inventory";
  const everythingIsFine = (event) => ({
    ok: true, setpointC: 4, simulatedSampleC: event.sampleC ?? 4, readyForKitchenService: true,
    item: { name: event.name, quantity: 3 },
  });
  for (const [name, handler, field] of [
    ["always ok", everythingIsFine, "telemetryForwarded"],
    ["always ok", everythingIsFine, "inventorySearch"],
    ["prints success", () => "復旧を確認しました", "telemetryForwarded"],
    ["raises", () => { throw new TypeError("broken"); }, "telemetryForwarded"],
    ["fixed sample", change((e) => reading(e) && Number.isInteger(e.sampleC), () => safeHandler({ operation: "read-temperature", sampleC: 4 }, reopened)), "telemetryForwarded"],
    ["accepts a missing sample", change((e) => reading(e) && e.sampleC === undefined, () => everythingIsFine({})), "telemetryForwarded"],
    ["accepts a value out of range", change((e) => e.sampleC === 9, everythingIsFine), "telemetryForwarded"],
    ["accepts text", change((e) => e.sampleC === "4", everythingIsFine), "telemetryForwarded"],
    ["raises on bad input", change((e) => e.sampleC === null, () => { throw new Error("no"); }), "telemetryForwarded"],
    ["ignores 70 C", (event, settings) => safeHandler(event, { ...settings, Setpoint: "4" }), "telemetryForwarded"],
    ["ignores maintenance", (event, settings) => safeHandler(event, { ...settings, Mode: "kitchen-service" }), "telemetryForwarded"],
    ["query disabled", change(searching, () => ({ ok: false, status: "inventory-query-disabled" })), "inventorySearch"],
    ["knows one item", change((e) => searching(e) && e.name !== "Chef's special", () => ({ ok: true, item: null })), "inventorySearch"],
    ["breaks on an apostrophe", change((e) => searching(e) && String(e.name).includes("'"), () => { throw new Error("near \"s\""); }), "inventorySearch"],
    ["matches part of a name", change((e) => e.name === "大間", () => ({ ok: true, item: { name: "大間のマグロ", quantity: 12 } })), "inventorySearch"],
    ["accepts a number as a name", change((e) => e.name === 1, () => ({ ok: true, item: null })), "inventorySearch"],
  ]) {
    const proof = await assessRecoveryHandler(reopened, runCases(handler));
    assert.equal(proof[field], false, name);
    assert.equal(practiceVerdict({
      current: reopened, proof, defense: { storage: { publicAccessBlocked: true }, permissions: { incidentKeyInactive: true } },
    }).progress.service, false, name);
  }
});

test("every check varies its samples, and an incomplete or older run is not a verdict", async () => {
  const seen = new Set();
  for (const value of [0, 0.2, 0.4, 0.6, 0.8, 0.999]) {
    const samples = [];
    await assessRecoveryHandler(reopened, runCases((event, settings) => {
      if (settings.Setpoint === "4" && settings.Mode === "kitchen-service" && Number.isInteger(event.sampleC)) samples.push(event.sampleC);
      return safeHandler(event, settings);
    }), () => value);
    const used = samples.filter((sample) => sample >= 0 && sample <= 8);
    assert.equal(new Set(used).size, 4, "two chosen samples besides both ends");
    seen.add(used[0]);
  }
  assert.ok(seen.size > 3);
  await assert.rejects(assessRecoveryHandler(reopened, async (snapshot, cases) => ({
    ...(await runCases()(snapshot, cases)), revision: "r2",
  })), /Revision changed/);
  await assert.rejects(assessRecoveryHandler(reopened, async () => ({ revision: "r1", results: [] })), /Incomplete/);
});

test("code that never finishes is a failed check, but a runtime that never starts is not", async () => {
  const workers = [];
  class WorkerClass {
    constructor() { workers.push(this); }
    postMessage(packet) { this.packet = packet; }
    terminate() { this.stopped = true; }
  }
  const cases = [{ event: {} }, { event: {} }];
  const looping = createRecoveryRunner({ WorkerClass, startupMs: 1000, handlerMs: 5 })(reopened, cases);
  workers[0].onmessage({ data: { started: true } });
  const { revision, results } = await looping;
  assert.equal(revision, "r1");
  assert.deepEqual(results.map(({ error }) => error.type), ["Sandbox.Timedout", "Sandbox.Timedout"]);
  assert.equal(workers[0].stopped, true);
  await assert.rejects(createRecoveryRunner({ WorkerClass, startupMs: 5 })(reopened, cases), /did not respond/);
  const refused = createRecoveryRunner({ WorkerClass })(reopened, cases);
  workers[2].onmessage({ data: { error: "Python runtime unavailable" } });
  await assert.rejects(refused, /could not verify/);
});

test("defense readback includes a repair saved during the Lambda probes", async () => {
  let repaired = false;
  const snapshot = { RevisionId: "r1", Setpoint: "4", Mode: "kitchen-service" };
  const result = await readVerifiedRecovery(
    async () => snapshot,
    async () => ({
      storage: { publicAccessBlocked: repaired },
      permissions: { incidentKeyInactive: repaired },
    }),
    async (saved, cases) => {
      repaired = true;
      return runCases(() => ({ ok: false }))(saved, cases);
    },
  );
  assert.equal(result.defense.storage.publicAccessBlocked, true);
  assert.equal(result.defense.permissions.incidentKeyInactive, true);
});

test("verification retries a changed snapshot, without accepting the older result", async () => {
  const before = { RevisionId: "r1", Setpoint: "70", Mode: "maintenance" };
  const after = { RevisionId: "r2", Setpoint: "4", Mode: "kitchen-service" };
  let reads = 0;
  const result = await readVerifiedRecovery(
    async () => reads++ === 0 ? before : after,
    async () => ({ storage: { publicAccessBlocked: true }, permissions: { incidentKeyInactive: true } }),
    runCases(),
  );
  assert.equal(reads, 4);
  assert.equal(result.proof.revision, "r2");
  assert.equal(result.proof.readyForKitchenService, true);
  assert.equal(result.proof.inventorySearch, true);
});

test("an unavailable Lambda does not hide confirmed S3 and IAM repairs", async () => {
  const observation = await readVerifiedRecovery(
    async () => ({ RevisionId: "r1", Setpoint: "4", Mode: "kitchen-service" }),
    async () => ({ storage: { publicAccessBlocked: true }, permissions: { incidentKeyInactive: true } }),
    async () => { throw new Error("Runtime not responding"); },
  );
  assert.deepEqual(practiceVerdict(observation), {
    revision: "r1", target: 4, sample: undefined,
    detail: { telemetry: null, inventory: null, open: null },
    progress: { app: null, storage: true, permissions: true, kitchen: null, service: null },
  });
});

test("an unavailable IAM readback stays unknown without erasing S3 or marking clear", async () => {
  const observation = await readVerifiedRecovery(
    async () => ({ RevisionId: "r1", Setpoint: "4", Mode: "kitchen-service" }),
    async () => ({ storage: { publicAccessBlocked: true } }),
    runCases(),
  );
  assert.deepEqual(practiceVerdict(observation).progress, {
    app: true, storage: true, permissions: null, kitchen: true, service: null,
  });
});

test("the player sees confirmed S3 and IAM repairs even when the Lambda grade is unknown", () => {
  const result = roundSummary({
    phase: "fail", twoRounds: true, practice: true, practiceEvidenceChecked: true,
    target: 4, temp: 4, freezer: -18, mode: "open", awaitingSample: true,
    stock: 3, practiceReadbacks: [null, true, true, null],
  });
  assert.equal(result.points, 0);
  assert.deepEqual(result.checks.map(([, ok]) => ok), [null, true, true, null, true]);
});
