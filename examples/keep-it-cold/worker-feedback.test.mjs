import assert from "node:assert/strict";
import { once } from "node:events";
import test from "node:test";
import { Worker } from "node:worker_threads";

test("the game worker posts a new early-check reason on every click", { timeout: 8_000 }, async (t) => {
  const entry = new URL("./web/worker.js", import.meta.url);
  const code = `
    import { parentPort } from "node:worker_threads";
    globalThis.self = {};
    globalThis.postMessage = (state) => parentPort.postMessage(state);
    globalThis.setInterval = () => undefined;
    await import(${JSON.stringify(entry.href)});
    parentPort.on("message", (data) => globalThis.self.onmessage({ data }));
  `;
  const worker = new Worker(new URL(`data:text/javascript,${encodeURIComponent(code)}`));
  t.after(() => worker.terminate());
  const act = async (action) => {
    const changed = once(worker, "message");
    worker.postMessage(action);
    const [state] = await changed;
    return state;
  };
  const opening = await act("start");
  assert.equal(opening.phase, "running");
  assert.equal(opening.beginnerNotice.kind, "app");
  worker.postMessage("tick");
  assert.equal((await act("dismiss-incident")).t, 0);
  for (const count of [1, 2]) {
    const result = (await act("check")).checkResult;
    assert.equal(result.count, count);
    assert.equal(result.ok, false);
    assert.match(result.reason, /まだ途中/);
    assert.doesNotMatch(result.reason, /S3|キー/);
  }
});
