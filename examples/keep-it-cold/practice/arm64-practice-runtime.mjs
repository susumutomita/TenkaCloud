import { bindArm64ConsoleSession } from "./arm64-console-session.mjs";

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

function createParticipantConnection(child, wire, forget) {
  let closing;
  function close() {
    if (!closing) closing = Promise.allSettled([
      Promise.resolve().then(() => wire.close()),
      Promise.resolve().then(() => child.close()),
    ]).then((results) => {
      forget();
      const childResult = results[1];
      if (childResult.status === "rejected") throw childResult.reason;
    });
    return closing;
  }
  function ended() {
    if (!closing) wire.close().finally(forget).catch(() => undefined);
  }
  Promise.resolve(child.ended).then(ended, ended);
  return { ...wire, close };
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
  signal?.throwIfAborted();
  let guest;
  let ready = false;
  let ended = false;
  const upstreamAbort = () => {
    cancel.abort(signal?.reason);
    // During startup the catch below owns the possibly still pending guest.
    // After handoff, canceling the game must also close the live guest.
    if (ready) stop().catch(() => undefined);
  };
  signal?.addEventListener("abort", upstreamAbort, { once: true });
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
  // The simulator and the player have different OS accounts. Runtime binaries
  // and the server token live in the simulator's private home, not the PTY's.
  let simulatorStart;
  function startSimulator() {
    ensureActive();
    if (!simulatorStart) simulatorStart = launchSimulator();
    return simulatorStart;
  }
  async function launchSimulator() {
    ensureActive();
    const bytes = payload.simulator;
    if (!bytes || bytes.length < 64 || bytes[0] !== 0x7f || bytes[1] !== 0x45 ||
        bytes[2] !== 0x4c || bytes[3] !== 0x46 || bytes[4] !== 2 || bytes[5] !== 1 ||
        bytes[18] !== 183 || bytes[19] !== 0) {
      throw new Error("Missing trusted ARM64 Simulator executable");
    }
    const home = "/home/simhost";
    const executable = home + "/simulator";
    const checked = async (file, args) => {
      const result = await command(file, args, { user: "root" });
      if (result.exitCode !== 0) throw new Error("Could not prepare the private Simulator runtime");
    };
    await checked("/usr/sbin/useradd", ["--create-home", "--shell", "/usr/sbin/nologin", "simhost"]);
    await checked("/usr/bin/chmod", ["0700", home]);
    await checked("/usr/bin/install", ["-m", "0500", "-o", "simhost", "/mnt/tenka-practice/simulator", executable]);
    const process = await guest.spawn(
      "/usr/bin/env",
      ["GOMAXPROCS=1", "GOMEMLIMIT=350MiB", executable, "--listen", "127.0.0.1:4566",
        "--state", ":memory:", "--token-file", home + "/server-token"],
      { user: "simhost", cwd: home, cols: 80, rows: 24 },
    );
    if (ended || cancel.signal.aborted) {
      await process.close();
      ensureActive();
    }
    sockets.add(process);
    const dispose = () => sockets.delete(process);
    Promise.resolve(process.ended).then(dispose, dispose);
    // Keep child output drained; never export its privileged startup output
    // or secrets to the player terminal.
    process.output.pipeTo(new WritableStream({ write() { return undefined; } }), {
      signal: cancel.signal,
    }).catch(() => undefined);
  }
  try {
    guest = await createKernel({
      distro,
      signal: cancel.signal,
      memoryMiB,
      mounts: { "/mnt/tenka-practice": payload },
    });
    ensureActive();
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

  ready = true;
  let consoleSessionStart;
  function openConsoleSession() {
    ensureActive();
    if (consoleSessionStart) return consoleSessionStart;
    const starting = (async () => {
      const helper = "/home/simhost/browser-console-session";
      const result = await command("/usr/bin/install", [
        "-m", "0500", "-o", "simhost", "/mnt/tenka-practice/console-op", helper,
      ], { user: "root" });
      if (result.exitCode !== 0) throw new Error("Could not install native console session support");
      ensureActive();
      // No shell or browser-selected principal. Each new connection gets
      // its own private pipe and guest-side cookie jar.
      const child = await guest.spawn(helper, ["--arm64-practice-console"], {
        user: "simhost", cwd: "/home/simhost", pty: false,
      });
      let wire;
      try {
        ensureActive();
        wire = bindArm64ConsoleSession(child, { signal: cancel.signal });
      } catch (error) {
        await child.close();
        throw error;
      }
      const forget = () => {
        sockets.delete(connection);
        if (consoleSessionStart === starting) consoleSessionStart = undefined;
      };
      const connection = createParticipantConnection(child, wire, forget);
      sockets.add(connection);
      return connection;
    })();
    consoleSessionStart = starting;
    starting.catch(() => {
      if (consoleSessionStart === starting) consoleSessionStart = undefined;
    });
    return starting;
  }
  return {
    command,
    terminal,
    startSimulator,
    openConsoleSession,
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
