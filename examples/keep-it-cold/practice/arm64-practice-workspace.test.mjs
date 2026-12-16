import assert from "node:assert/strict";
import test from "node:test";
import { arm64Workspace, prepareArm64Workspace } from "./arm64-practice-workspace.mjs";

test("the participant owns only the guest working copy, at a stable terminal path", async () => {
  const calls = [];
  const guest = { async command(...args) { calls.push(args); return { exitCode: 0 }; } };
  assert.equal(await prepareArm64Workspace(guest), "/home/practice/fridge");
  assert.deepEqual(calls[2], [
    "/usr/bin/install",
    ["-m", "0600", "-o", "practice", "/mnt/tenka-practice/starter-controller.py", arm64Workspace + "/app/index.py"],
    { user: "root" },
  ]);
  assert.deepEqual(calls[3], ["/usr/bin/test", ["-w", arm64Workspace + "/app/index.py"], { user: "practice" }]);
});

test("a failed copy stops instead of exposing a half-ready workspace", async () => {
  const calls = [];
  const guest = { async command(...args) { calls.push(args); return { exitCode: calls.length === 3 ? 1 : 0 }; } };
  await assert.rejects(prepareArm64Workspace(guest), /could not be prepared/);
  assert.equal(calls.length, 3);
});
