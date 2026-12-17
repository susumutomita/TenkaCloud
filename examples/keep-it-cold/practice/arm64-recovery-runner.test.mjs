import assert from "node:assert/strict";
import test from "node:test";
import { createArm64RecoveryRunner } from "./arm64-recovery-runner.mjs";

function sandbox(options) {
  const workers = [];
  class WorkerClass {
    constructor(url, init) {
      this.url = url;
      this.init = init;
      this.terminations = 0;
      workers.push(this);
    }
    postMessage(packet) { this.packet = packet; }
    terminate() { this.terminations++; }
  }
  return { workers, run: createArm64RecoveryRunner({ WorkerClass, ...options }) };
}

test("each verification gets its own Worker and its exact saved snapshot and event", async () => {
  const { workers, run } = sandbox();
  const snapshot = { revision: "candidate" };
  const first = run(snapshot, { sampleC: 4 });
  const second = run(snapshot, { sampleC: 6 });
  const [a, b] = workers;
  assert.equal(a.url.pathname.split("/").at(-1), "recovery-worker.mjs");
  assert.equal(a.init.type, "module");
  assert.deepEqual(a.packet, { snapshot, event: { sampleC: 4 } });
  assert.deepEqual(b.packet, { snapshot, event: { sampleC: 6 } });
  b.onmessage({ data: { result: { reported: 6 } } });
  a.onmessage({ data: { result: { reported: 4 } } });
  assert.deepEqual(await Promise.all([first, second]), [{ reported: 4 }, { reported: 6 }]);
  assert.deepEqual(workers.map(w => w.terminations), [1, 1]);
});

test("stopped attempts terminate the Worker and cannot read a late result", async () => {
  const cancel = new AbortController();
  const { workers, run } = sandbox({ signal: cancel.signal });
  const pending = run({}, {});
  const oldReply = workers[0].onmessage;
  cancel.abort();
  oldReply({ data: { result: { ok: true } } });
  await assert.rejects(pending, { name: "AbortError" });
  await assert.rejects(run({}, {}), { name: "AbortError" });
  assert.equal(workers.length, 1);
  assert.equal(workers[0].terminations, 1);
});

test("a nonresponsive Worker times out rather than reporting a recovery", async () => {
  const { workers, run } = sandbox({ timeoutMs: 5 });
  await assert.rejects(run({}, {}), /did not respond/);
  assert.equal(workers[0].terminations, 1);
});
