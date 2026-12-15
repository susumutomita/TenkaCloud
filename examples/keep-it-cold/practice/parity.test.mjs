import assert from "node:assert/strict";
import test from "node:test";
import { assessRecoveryHandler, practiceProgress } from "./parity.mjs";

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
