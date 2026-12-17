// Run the same Python evaluator used by the existing exercise. Each
// verification owns a Worker so a retry cannot reuse another attempt's state.
export function createArm64RecoveryRunner({
  signal, WorkerClass = globalThis.Worker, timeoutMs = 35000,
} = {}) {
  return function runHandler(snapshot, event) {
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
      const deadline = setTimeout(() => fail("Recovery evaluator did not respond"), timeoutMs);
      signal?.addEventListener("abort", abort, { once: true });
      if (signal?.aborted) { abort(); return; }
      worker.onmessage = ({ data }) => {
        if (data?.result == null) { fail("The evaluator could not verify the saved change"); return; }
        finish(resolve, data.result);
      };
      worker.onerror = () => fail("Recovery evaluator is unavailable");
      worker.onmessageerror = () => fail("Recovery evaluator returned an unreadable response");
      try {
        worker.postMessage({ snapshot, event });
      } catch (error) {
        finish(reject, error);
      }
    });
  };
}
