// The page's only line to the exercise server. An answer resolves; silence, a crash or a
// refused operation rejects, so a caller can never mistake a missing result for a pass.

/** Loading the worker's files needs the network once, so the first answer may take longer. */
const START_TIMEOUT_MS = 15_000;
const ANSWER_TIMEOUT_MS = 4_000;

const newWorker = () =>
  new Worker(new URL("./server-worker.js?v=fac72cd656", import.meta.url), { type: "module" });

export function openSession(locale, { onLost, createWorker = newWorker } = {}) {
  const pending = new Map();
  let sequence = 0;
  let closed = false;
  const worker = createWorker();

  function close(reason = "closed") {
    if (closed) return;
    closed = true;
    worker.terminate();
    for (const { reject, timer } of pending.values()) {
      clearTimeout(timer);
      reject(new Error(reason));
    }
    pending.clear();
    if (reason !== "closed") onLost?.(reason);
  }

  worker.addEventListener("message", ({ data }) => {
    const waiting = pending.get(data.id);
    if (!waiting) return;
    pending.delete(data.id);
    clearTimeout(waiting.timer);
    if (data.failed) waiting.reject(new Error("refused"));
    else waiting.resolve(data.result);
  });
  worker.addEventListener("error", () => close("crashed"));
  worker.addEventListener("messageerror", () => close("crashed"));

  function send(op, body = {}) {
    if (closed) return Promise.reject(new Error("closed"));
    return new Promise((resolve, reject) => {
      const id = ++sequence;
      const limit = op === "start" ? START_TIMEOUT_MS : ANSWER_TIMEOUT_MS;
      const timer = setTimeout(() => close("timeout"), limit);
      pending.set(id, { resolve, reject, timer });
      worker.postMessage({ id, op, body });
    });
  }

  return { started: send("start", { locale }), send, close: () => close() };
}
