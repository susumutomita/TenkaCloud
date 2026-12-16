// The game owns this single browser-local Linux instance. Callers pass the
// verified guest payload; browser network access is not passed to the guest.
const loopback = "http://127.0.0.1:4566";
const bootstrapPaths = new Set([
  "/_simulator/console/",
  "/_simulator/login",
  "/_simulator/console/app.js",
  "/_simulator/console/app.css",
  "/_simulator/v1/capabilities",
]);
const fileName = /^[a-z0-9][a-z0-9._-]*$/;

async function closeChild(child) {
  await child.close();
}

export async function startArm64Guest({
  createKernel,
  distro,
  files,
  signal,
  memoryMiB = 768,
  onKernelOutput = () => undefined,
}) {
  if (typeof createKernel !== "function" || !distro || !files || !Number.isSafeInteger(memoryMiB) || memoryMiB < 256) {
    throw new TypeError("Expected an ARM64 kernel, verified distro and guest assets");
  }
  const payload = Object.create(null);
  for (const [name, bytes] of Object.entries(files)) {
    if (!fileName.test(name) || !(bytes instanceof Uint8Array)) throw new TypeError("Invalid ARM64 guest asset");
    payload[name] = bytes;
  }

  const cancel = new AbortController();
  const upstreamAbort = () => cancel.abort(signal?.reason);
  signal?.throwIfAborted();
  signal?.addEventListener("abort", upstreamAbort, { once: true });
  let guest;
  let ended = false;
  const sockets = new Set();
  let stopResult;
  const stop = () => {
    if (stopResult) return stopResult;
    ended = true;
    cancel.abort();
    signal?.removeEventListener("abort", upstreamAbort);
    stopResult = (async () => {
      try {
        await Promise.allSettled([...sockets].map(closeChild));
        sockets.clear();
        await guest?.stop();
      } finally {
        cancel.abort();
      }
    })();
    return stopResult;
  };
  const ensureActive = () => {
    if (ended) throw new Error("ARM64 guest has stopped");
    cancel.signal.throwIfAborted();
  };
  async function command(file, args = [], options) {
    ensureActive();
    const result = await guest.exec(file, args, options);
    ensureActive();
    return result;
  }
  async function terminal({ cols, rows, cwd = "/home/practice" }) {
    ensureActive();
    // The SDK's default PS1 uses Bash escapes, which Debian's /bin/sh prints literally.
    const child = await guest.spawn("/usr/bin/env", ["PS1=$ ", "TERM=xterm-256color", "/bin/sh", "-i"], {
      user: "practice", cwd, cols, rows,
    });
    if (ended || cancel.signal.aborted) {
      await child.close();
      ensureActive();
    }
    sockets.add(child);
    const forget = () => sockets.delete(child);
    Promise.resolve(child.ended).then(forget, forget);
    return child;
  }
  try {
    guest = await createKernel({
      distro,
      signal: cancel.signal,
      memoryMiB,
      mounts: { "/mnt/tenka-practice": payload },
    });
    guest.onOutput(onKernelOutput);
    const arch = await command("uname", ["-m"]);
    const bits = await command("getconf", ["LONG_BIT"]);
    if (arch.exitCode || bits.exitCode || arch.stdout.trim() !== "aarch64" || bits.stdout.trim() !== "64") {
      throw new Error("Unexpected practice Linux architecture");
    }
  } catch (error) {
    await stop().catch(() => undefined);
    throw error;
  }

  return {
    command,
    terminal,
    stop,
    // This public-bootstrap evidence is read-only. Authenticated project
    // routes will be connected by a separate session-bound transport.
    consoleBootstrap(path) {
      ensureActive();
      if (!bootstrapPaths.has(path)) throw new TypeError("Unknown stock console bootstrap route");
      return guest.fetch(loopback + path, { method: "GET" });
    },
  };
}

// Hand bytes between the ordinary xterm UI and the guest's real PTY. There is
// no command parser here. Each attach owns its handlers and can be closed.
export function wireArm64Terminal(terminal, pty, { onError = () => undefined } = {}) {
  const abort = new AbortController();
  const encode = new TextEncoder();
  let commands = Promise.resolve();
  let closeResult;
  const operation = (run) => {
    commands = commands.then(() => {
      if (!abort.signal.aborted) return run();
    }).catch((error) => {
      if (!abort.signal.aborted) onError(error);
    });
  };
  const input = terminal.onData((text) => operation(() => pty.write(encode.encode(text))));
  const resize = terminal.onResize(({ cols, rows }) => operation(() => pty.resize(cols, rows)));
  const output = pty.output.pipeTo(new WritableStream({
    write(bytes) {
      return new Promise((done) => {
        const complete = () => {
          abort.signal.removeEventListener("abort", complete);
          done();
        };
        if (abort.signal.aborted) complete();
        else {
          abort.signal.addEventListener("abort", complete, { once: true });
          terminal.write(bytes, complete);
        }
      });
    },
  }), { signal: abort.signal }).catch((error) => {
    if (!abort.signal.aborted) onError(error);
  });

  function close() {
    if (!closeResult) {
      input.dispose();
      resize.dispose();
      abort.abort();
      closeResult = Promise.resolve().then(() => pty.close());
    }
    return closeResult;
  }
  return { close, output };
}
