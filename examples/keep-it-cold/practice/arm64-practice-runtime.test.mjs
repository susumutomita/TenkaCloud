import assert from "node:assert/strict";
import test from "node:test";
import { startArm64Guest, wireArm64Terminal } from "./arm64-practice-runtime.mjs";

function fixture() {
  const calls = [];
  let closeChild;
  const ended = new Promise(resolve => { closeChild = resolve; });
  const child = { ended, output: new ReadableStream(), close() { calls.push(["terminal.close"]); closeChild(); } };
  const guest = {
    onOutput(fn) { calls.push(["output", fn]); },
    async exec(file, args, options) {
      calls.push(["exec", file, args, options]);
      return { exitCode: 0, stdout: file === "uname" ? "aarch64\n" : "64\n" };
    },
    async spawn(file, args, options) { calls.push(["spawn", file, args, options]); return child; },
    fetch(url, init) { calls.push(["fetch", url, init]); return Promise.resolve(new Response("sandbox")); },
    stop() { calls.push(["stop"]); },
  };
  const input = {
    distro: "/assets/debian.erofs",
    files: { simulator: new Uint8Array([1, 2, 3]) },
    async createKernel(options) { calls.push(["launch", options]); return guest; },
  };
  return { calls, guest, input };
}

test("starts a real-runtime interface only with a 64-bit ARM guest contract", async () => {
  const { calls, input } = fixture();
  const sandbox = await startArm64Guest(input);
  assert.deepEqual(calls.filter(x => x[0] === "exec").map(x => x.slice(1,3)), [
    ["uname", ["-m"]],
    ["getconf", ["LONG_BIT"]],
  ]);
  const [{ 1: options }] = calls.filter(x => x[0] === "launch");
  assert.equal("network" in options, false);
  assert.equal("net" in options, false);
  assert.deepEqual(Object.keys(options.mounts), ["/mnt/tenka-practice"]);
  await sandbox.terminal({ cols: 100, rows: 30 });
  assert.deepEqual(calls.at(-1), [
    "spawn", "/usr/bin/env", ["PS1=$ ", "TERM=xterm-256color", "/bin/sh", "-i"],
    { user: "practice", cwd: "/home/practice", cols:100, rows:30 },
  ]);
  await Promise.all([sandbox.stop(),sandbox.stop()]);
  assert.equal(calls.filter(x => x[0] === "stop").length, 1);
  assert.equal(calls.filter(x => x[0] === "terminal.close").length, 1);
  await assert.rejects(() => sandbox.command("pwd"), /has stopped/);
});

test("non-ARM64 or aborted startup cannot become a ready game", async () => {
  const { calls, guest, input } = fixture();
  guest.exec = async () => ({ exitCode: 0, stdout: "i386\n" });
  await assert.rejects(() => startArm64Guest(input), /Unexpected practice Linux architecture/);
  assert.equal(calls.at(-1)[0], "stop");
  const ctrl = new AbortController();
  ctrl.abort();
  const unused = fixture();
  await assert.rejects(() => startArm64Guest({ ...unused.input, signal: ctrl.signal }), {name:"AbortError"});
  assert.equal(unused.calls.length, 0);
});

test("the stock bootstrap adapter has a fixed guest-only read origin", async () => {
  const { input, calls } = fixture();
  const sandbox = await startArm64Guest(input);
  await sandbox.consoleBootstrap("/_simulator/console/");
  assert.deepEqual(calls.at(-1), ["fetch", "http://127.0.0.1:4566/_simulator/console/", {method:"GET"}]);
  for (const path of ["/", "/_simulator/logout", "https://example.invalid", "/_simulator/console/?p=x"]) {
    assert.throws(() => sandbox.consoleBootstrap(path), /Unknown stock console bootstrap route/);
  }
  await sandbox.stop();
});

test("an invalid mount path never reaches the kernel", async () => {
  const {input,calls} = fixture();
  await assert.rejects(() => startArm64Guest({ ...input, files: { "../local": new Uint8Array() } }), /Invalid ARM64 guest asset/);
  assert.equal(calls.length, 0);
});

test("the visible terminal sends UTF-8 bytes and window size to the real PTY interface", async () => {
  let onInput, onResize, push;
  const actions = [];
  const terminal = {
    onData(fn) { onInput = fn; return { dispose: () => actions.push(["input disposed"]) }; },
    onResize(fn) { onResize = fn; return { dispose: () => actions.push(["resize disposed"]) }; },
    write(bytes, done) { actions.push(["guest output", new TextDecoder().decode(bytes)]); done(); },
  };
  const pty = {
    output: new ReadableStream({ start(ctrl) { push = ctrl; } }),
    async write(bytes) { actions.push(["guest input", new TextDecoder().decode(bytes)]); },
    async resize(cols, rows) { actions.push(["guest resize", cols, rows]); },
    close() { actions.push(["guest closed"]); },
  };
  const wire = wireArm64Terminal(terminal, pty);
  onInput("温度\n");
  onResize({ cols: 90, rows: 27 });
  push.enqueue(new TextEncoder().encode("4℃"));
  push.close();
  await wire.output;
  assert.deepEqual(actions.filter(x => x[0] === "guest input" || x[0] === "guest resize"), [
    ["guest input", "温度\n"], ["guest resize", 90, 27],
  ]);
  assert.deepEqual(actions.filter(x => x[0] === "guest output"), [["guest output", "4℃"]]);
  await Promise.all([wire.close(), wire.close()]);
  onInput("stale input");
  await Promise.resolve();
  assert.equal(actions.filter(x => x[0] === "guest input").length, 1);
  assert.deepEqual(actions.slice(-3), [["input disposed"], ["resize disposed"], ["guest closed"]]);
});

test("closing an old session unblocks output even after xterm stopped servicing writes", {timeout:2000}, async () => {
  let outputWritten;
  const pending = new Promise(resolve => { outputWritten = resolve; });
  const pty = {
    output: new ReadableStream({ start(ctrl) { ctrl.enqueue(new Uint8Array([65])); } }),
    close: () => undefined,
  };
  const terminal = {
    onData() { return { dispose: () => undefined }; },
    onResize() { return { dispose: () => undefined }; },
    write() { outputWritten(); },
  };
  const wire = wireArm64Terminal(terminal, pty);
  await pending;
  await wire.close();
  await wire.output;
});

test("the real Simulator starts once under another unprivileged account", async () => {
  const { calls, input } = fixture();
  const elf = new Uint8Array(64);
  elf.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]);
  elf[18] = 183;
  const sandbox = await startArm64Guest({ ...input, files: { simulator: elf } });
  await Promise.all([sandbox.startSimulator(), sandbox.startSimulator()]);
  const launches = calls.filter(([op]) => op === "spawn");
  assert.equal(launches.length, 1);
  const [[, executable, args, options]] = launches;
  assert.equal(executable, "/usr/bin/env");
  assert.equal(options.user, "simhost");
  assert.ok(args.includes("127.0.0.1:4566"));
  assert.ok(!args.includes("--unsafe-no-auth"));
  assert.ok(calls.some(([op, name, params]) => op === "exec" && name === "/usr/bin/chmod" && params[0] === "0700"));
  await sandbox.stop();
  assert.throws(() => sandbox.startSimulator(), /has stopped/);
});

test("the Simulator is not launched from a payload with a different ELF machine", async () => {
  const { calls, input } = fixture();
  const sandbox = await startArm64Guest(input);
  await assert.rejects(sandbox.startSimulator(), /trusted ARM64 Simulator executable/);
  assert.ok(!calls.some(([op]) => op === "spawn"));
  await sandbox.stop();
});

test("aborting a live game closes the terminal and guest without a separate stop call", async () => {
  const { calls, input } = fixture();
  const controller = new AbortController();
  const sandbox = await startArm64Guest({ ...input, signal: controller.signal });
  await sandbox.terminal({ cols: 80, rows: 25 });
  controller.abort();
  await assert.rejects(() => sandbox.command("pwd"), /has stopped/);
  await sandbox.stop();
  assert.deepEqual(calls.filter(([name]) => ["terminal.close", "stop"].includes(name)), [
    ["terminal.close"], ["stop"],
  ]);
});

test("a kernel that returns after cancellation is closed before probing the guest", async () => {
  const { calls, guest, input } = fixture();
  const controller = new AbortController();
  let finish;
  const kernel = new Promise(resolve => { finish = resolve; });
  const starting = startArm64Guest({ ...input, signal: controller.signal, createKernel: () => kernel });
  controller.abort();
  finish(guest);
  await assert.rejects(starting, { name: "AbortError" });
  assert.deepEqual(calls, [["stop"]]);
});

test("the arm64 console launches one private participant-only auth pipe until the console is closed", async () => {
  const { calls, guest, input } = fixture();
  const encoder = new TextEncoder();
  guest.spawn = async (file, args, options) => {
    calls.push(["spawn", file, args, options]);
    let replies;
    return {
    ended: new Promise(() => { /* remains active until stopped */ }),
    async close() { calls.push(["console.close"]); },
    stdin: new WritableStream({
      write(chunk) {
        const message = JSON.parse(new TextDecoder().decode(chunk));
        assert.equal(message.action, "status");
        replies.enqueue(encoder.encode('{"ok":false}\n'));
      },
    }),
    stdout: new ReadableStream({ start(controller) { replies = controller; } }),
    stderr: new ReadableStream(),
    };
  };
  const sandbox = await startArm64Guest(input);
  const [a, b] = await Promise.all([sandbox.openConsoleSession(), sandbox.openConsoleSession()]);
  assert.equal(a, b);
  assert.deepEqual(calls.filter(([tag]) => tag === "spawn"), [[
    "spawn", "/home/simhost/browser-console-session", ["--arm64-practice-console"],
    { user: "simhost", cwd: "/home/simhost", pty: false },
  ]]);
  assert.equal(await a.status(), false);
  await a.close();
  const next = await sandbox.openConsoleSession();
  assert.notEqual(next, a);
  assert.equal(await next.status(), false);
  await sandbox.stop();
  await assert.rejects(next.status(), { name: "AbortError" });
  assert.equal(calls.filter(([tag]) => tag === "spawn").length, 2);
  assert.equal(calls.filter(([tag]) => tag === "console.close").length, 2);
});
