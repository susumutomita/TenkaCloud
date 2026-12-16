// This is a private unkernel pipe, not a browser cookie store or network
// proxy. The guest's native login accepts or rejects the participant. Only
// auth results and scoped log data come back. Never a Cookie or token.
export function bindArm64ConsoleSession(process, { signal } = {}) {
  signal?.throwIfAborted();
  const input = process.stdin.getWriter();
  const output = process.stdout.getReader();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let waiting = Promise.resolve();
  let partial = "";
  let closed;
  const onAbort = () => { close().catch(() => undefined); };
  signal?.addEventListener("abort", onAbort, { once: true });
  process.stderr.cancel().catch(() => undefined);

  function close() {
    if (!closed) {
      signal?.removeEventListener("abort", onAbort);
      closed = Promise.allSettled([output.cancel(), input.abort()]).then(() => undefined);
    }
    return closed;
  }

  async function readReply(logs) {
    const max = logs ? 256 * 1024 : 128;
    for (;;) {
      const newline = partial.indexOf("\n");
      if (newline !== -1) {
        if (newline > max) throw new Error("Invalid console session reply");
        const packet = partial.slice(0, newline);
        partial = partial.slice(newline + 1);
        const value = JSON.parse(packet);
        const object = value && typeof value === "object" && !Array.isArray(value);
        if (!object || typeof value.ok !== "boolean" || Object.keys(value).length !== (logs && value.ok ? 2 : 1)) {
          throw new Error("Invalid console session reply");
        }
        if (!logs) return value.ok;
        if (!value.ok) return null;
        const entries = value.logs?.[logs];
        if (!value.logs || Object.keys(value.logs).length !== 1 || !Array.isArray(entries)) {
          throw new Error("Invalid console log response");
        }
        return value.logs;
      }
      const { value, done } = await output.read();
      if (done) throw new Error("Console session ended");
      partial += decoder.decode(value, { stream: true });
      if (partial.length > max) throw new Error("Invalid console session reply");
    }
  }

  function request(action, logs) {
    const task = waiting.then(async () => {
      signal?.throwIfAborted();
      if (closed) throw new Error("Console session ended");
      try {
        await input.write(encoder.encode(JSON.stringify({ action }) + "\n"));
        return await readReply(logs);
      } catch {
        await close();
        throw new Error("Could not verify the participant console session");
      }
    });
    waiting = task.catch(() => undefined);
    return task;
  }

  return {
    open: () => request("open"),
    status: () => request("status"),
    signOut: () => request("sign-out"),
    readLogs(kind) {
      const key = { "log-groups": "logGroups", "log-streams": "logStreams", "log-app": "events", "log-changes": "events" };
      if (!Object.hasOwn(key, kind)) return Promise.reject(new TypeError("Unknown console log read"));
      return request(kind, key[kind]);
    },
    close,
  };
}
