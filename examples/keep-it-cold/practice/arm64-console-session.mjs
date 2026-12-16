// This is a private unkernel pipe, not a browser cookie store or network
// proxy. The guest's native login accepts or rejects the participant. Only
// an auth result comes back: no Cookie, token or arbitrary transport commands.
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

  async function readReply() {
    for (;;) {
      const newline = partial.indexOf("\n");
      if (newline !== -1) {
        const packet = partial.slice(0, newline);
        partial = partial.slice(newline + 1);
        const value = JSON.parse(packet);
        if (!value || Object.keys(value).length !== 1 || typeof value.ok !== "boolean") {
          throw new Error("Invalid console session reply");
        }
        return value.ok;
      }
      const { value, done } = await output.read();
      if (done) throw new Error("Console session ended");
      partial += decoder.decode(value, { stream: true });
      if (partial.length > 128) throw new Error("Invalid console session reply");
    }
  }

  function request(action, token) {
    const task = waiting.then(async () => {
      signal?.throwIfAborted();
      if (closed) throw new Error("Console session ended");
      try {
        await input.write(encoder.encode(JSON.stringify({ action, token }) + "\n"));
        return await readReply();
      } catch {
        await close();
        throw new Error("Could not verify the participant console session");
      }
    });
    waiting = task.catch(() => undefined);
    return task;
  }

  return {
    signIn(token) {
      if (typeof token !== "string" || !/^[A-Za-z0-9_-]{32,256}$/.test(token)) {
        return Promise.resolve(false);
      }
      return request("sign-in", token);
    },
    status: () => request("status"),
    signOut: () => request("sign-out"),
    close,
  };
}
