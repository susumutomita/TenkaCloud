import assert from "node:assert/strict";
import test from "node:test";
import { practiceProgress } from "./parity.mjs";

function recovered() {
  return {
    deployedRevision: "rev2",
    handler: {
      revision: "rev2",
      telemetryForwarded: true,
      setpointC: 4,
      sampleForwarded: true,
      readyForKitchenService: true,
    },
    storage: { publicAccessBlocked: true },
    permissions: { emergencyGrantActive: false },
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
    (p) => { p.permissions.emergencyGrantActive = true; },
    (p) => { p.storage.publicAccessBlocked = false; },
  ]) {
    const candidate = recovered();
    mutate(candidate);
    assert.equal(practiceProgress(candidate).service, false);
  }
});
