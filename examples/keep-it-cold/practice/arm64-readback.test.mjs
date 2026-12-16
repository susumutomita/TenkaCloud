import assert from "node:assert/strict";
import test from "node:test";
import { prepareArm64Readbacks } from "./arm64-readback.mjs";

test("the shared grader reads actual snapshot and defense fields via the dedicated read-only operator", async () => {
  const events = [];
  const reader = await prepareArm64Readbacks({
    async command(file, args, { user }) {
      events.push([file, args, user]);
      if (file === "/usr/bin/install") return { exitCode: 0 };
      const body = args[1] === "defense-readback" ?
        { storage: { publicAccessBlocked: true }, permissions: { incidentKeyInactive: true } } :
        { Setpoint: "4", Mode: "kitchen-service", RevisionId: "restored" };
      return { exitCode: 0, stdout: JSON.stringify({ status: 200, body }) };
    },
  });
  assert.equal((await reader.readSetpoint()).Setpoint, "4");
  const result = await reader.verify(async (_, { operation, name, sampleC }) => {
    if (operation === "search-inventory") return { revision: "restored", outcome: { ok: true, item: { name, quantity: 3 } } };
    const outcome = sampleC === undefined ? { ok: false } :
      { ok: true, setpointC: 4, simulatedSampleC: sampleC, readyForKitchenService: true };
    return { revision: "restored", outcome };
  });
  assert.deepEqual(result.progress, { app: true, storage: true, permissions: true, service: true });
  assert.deepEqual(events.slice(1).map(([, args, user]) => [args[1], user]), [
    ["device-setpoint", "simhost"], ["recovery-snapshot", "simhost"],
    ["defense-readback", "simhost"], ["recovery-snapshot", "simhost"],
  ]);
});
