import assert from "node:assert/strict";
import test from "node:test";
import { startArm64Guest } from "./arm64-practice-runtime.mjs";

function fixture() {
  const calls = [];
  let closeChild;
  const ended = new Promise(resolve => { closeChild = resolve; });
  const child = { ended, close() { calls.push(["terminal.close"]); closeChild(); } };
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
  assert.deepEqual(Object.keys(options.mounts), ["/mnt/tenka-practice"]);
  await sandbox.terminal({ cols: 100, rows: 30 });
  assert.deepEqual(calls.at(-1), ["spawn", undefined, undefined, { user: "practice", cwd: "/tmp/fridge", cols:100, rows:30 }]);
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
