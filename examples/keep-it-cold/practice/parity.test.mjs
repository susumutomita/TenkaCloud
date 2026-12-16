import assert from "node:assert/strict";
import test from "node:test";
import { roundSummary } from "../web/outcome.js";
import { assessRecoveryHandler, practiceProgress, practiceVerdict, readVerifiedRecovery } from "./parity.mjs";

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
    service: false,
  });
});

test("checks all required repair readbacks, current Lambda revision and live service", () => {
  assert.deepEqual(practiceProgress(recovered()), {
    app: true,
    storage: true,
    permissions: true,
    service: true,
  });
  for (const mutate of [
    (p) => { p.handler.revision = "rev1"; },
    (p) => { delete p.handler.revision; delete p.deployedRevision; },
    (p) => { p.handler.readyForKitchenService = false; },
    (p) => { p.handler.sampleForwarded = false; },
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

test("recovery checks measured values, not a fixed setpoint or transport success", async () => {
  const snapshot = { RevisionId: "r1" };
  const run = async (_snapshot, { operation, name, sampleC }) => {
    if (operation === "search-inventory") {
      return { revision: "r1", outcome: { ok: true, item: { name, quantity: 3 } } };
    }
    return {
      revision: "r1",
      outcome: sampleC === undefined
        ? { ok: false, status: "invalid-sample" }
        : { ok: true, setpointC: 4, simulatedSampleC: sampleC, readyForKitchenService: true },
    };
  };
  const success = await assessRecoveryHandler(snapshot, run);
  assert.equal(success.readyForKitchenService, true);
  assert.equal(success.inventorySearch, true);
  assert.equal((await assessRecoveryHandler(snapshot, async (s, ev) =>
    ev.operation === "search-inventory"
      ? { revision: s.RevisionId, outcome: { ok: false, status: "inventory-query-disabled" } }
      : run(s, ev))).inventorySearch, false);
  assert.equal((await assessRecoveryHandler(snapshot, (s, ev) => run(s, {
    ...ev, sampleC: ev.sampleC === 6 ? 4 : ev.sampleC,
  }))).telemetryForwarded, false);
  assert.equal((await assessRecoveryHandler(snapshot, (s, ev) => run(s, {
    ...ev, sampleC: ev.sampleC ?? 4,
  }))).telemetryForwarded, false);
  await assert.rejects(assessRecoveryHandler(snapshot, async (s, ev) => ({
    ...(await run(s, ev)), revision: ev.sampleC === 6 ? "r2" : "r1",
  })), /Revision changed/);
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
    async (_snapshot, { operation, name, sampleC }) => {
      if (operation === "search-inventory") {
        repaired = true;
        return { revision: "r1", outcome: { ok: true, item: { name, quantity: 3 } } };
      }
      return { revision: "r1", outcome: { ok: false, received: sampleC } };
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
    async (snapshot, { operation, name, sampleC }) => {
      if (operation === "search-inventory") {
        return { revision: snapshot.RevisionId, outcome: { ok: true, item: { name, quantity: 3 } } };
      }
      return {
        revision: snapshot.RevisionId,
        outcome: sampleC === undefined || snapshot.Setpoint !== "4"
          ? { ok: false }
          : { ok: true, setpointC: 4, simulatedSampleC: sampleC, readyForKitchenService: true },
      };
    },
  );
  assert.equal(reads, 4);
  assert.equal(result.proof.revision, "r2");
  assert.equal(result.proof.readyForKitchenService, true);
});

test("an unavailable Lambda does not hide confirmed S3 and IAM repairs", async () => {
  const observation = await readVerifiedRecovery(
    async () => ({ RevisionId: "r1", Setpoint: "4", Mode: "kitchen-service" }),
    async () => ({ storage: { publicAccessBlocked: true }, permissions: { incidentKeyInactive: true } }),
    async () => { throw new Error("Runtime not responding"); },
  );
  assert.deepEqual(practiceVerdict(observation), {
    target: 4, sample: undefined,
    progress: { app: null, storage: true, permissions: true, service: null },
  });
});

test("an unavailable IAM readback stays unknown without erasing S3 or marking clear", async () => {
  const observation = await readVerifiedRecovery(
    async () => ({ RevisionId: "r1", Setpoint: "4", Mode: "kitchen-service" }),
    async () => ({ storage: { publicAccessBlocked: true } }),
    async (_, { operation, name, sampleC }) => {
      if (operation === "search-inventory") {
        return { revision: "r1", outcome: { ok: true, item: { name, quantity: 3 } } };
      }
      const outcome = sampleC === undefined ? { ok: false } :
        { ok: true, setpointC: 4, simulatedSampleC: sampleC, readyForKitchenService: true };
      return { revision: "r1", outcome };
    },
  );
  assert.deepEqual(practiceVerdict(observation).progress, {
    app: true, storage: true, permissions: null, service: null,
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
