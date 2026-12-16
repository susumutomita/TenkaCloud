import assert from "node:assert/strict";
import test from "node:test";
import { mountArm64Terminal } from "./arm64-terminal-view.mjs";

function fixture() {
  const seen = [];
  const document = { createElement() {
    return {
      clientWidth: 720, clientHeight: 300,
      setAttribute(name, value) { seen.push([name, value]); },
      append() { return undefined; }, addEventListener() { return undefined; }, removeEventListener() { return undefined; },
      remove() { seen.push("remove"); },
    };
  } };
  const startup = { before(host) { assert.equal(host.id, "practiceTerminalScreen"); } };
  let input;
  class Terminal {
    cols = 80;
    rows = 24;
    loadAddon() { return undefined; }
    open() { return undefined; }
    onData(cb) { input = cb; return { dispose() { seen.push("unbind input"); } }; }
    onResize() { return { dispose() { return undefined; } }; }
    write(_, done) { done(); }
    focus() { seen.push("focus"); }
    dispose() { seen.push("dispose"); }
  }
  class FitAddon { fit() { return undefined; } }
  class Observer { observe() { return undefined; } disconnect() { seen.push("unobserve"); } }
  const pty = {
    output: new ReadableStream(),
    write(bytes) { seen.push(new TextDecoder().decode(bytes)); },
    close() { seen.push("close"); },
  };
  const guest = { async terminal(options) { seen.push(options); return pty; } };
  return { seen, document, startup, guest, Terminal, FitAddon, Observer, pty, input: (s) => input(s) };
}

test("the existing terminal panel displays the guest PTY and releases resources on retry", async () => {
  const f = fixture();
  const view = await mountArm64Terminal(f.document, f.guest, f.startup, { ...f, cwd: "/home/practice" });
  view.focus();
  f.input("pwd\r");
  await Promise.resolve();
  await Promise.all([view.stop(), view.stop()]);
  assert.ok(f.seen.some(event => event?.cwd === "/home/practice" && event.cols === 80 && event.rows === 24));
  assert.ok(f.seen.includes("pwd\r"));
  for (const label of ["close", "dispose", "focus", "remove", "unobserve", "unbind input"]) {
    assert.equal(f.seen.filter(value => value === label).length, 1);
  }
});

test("retry during PTY allocation discards the late terminal, without a second session", async () => {
  const f = fixture();
  const abort = new AbortController();
  let resolve;
  const result = mountArm64Terminal(f.document, { terminal: () => new Promise(r => { resolve = r; }) }, f.startup, { ...f, signal: abort.signal });
  abort.abort();
  resolve(f.pty);
  await assert.rejects(result, { name: "AbortError" });
  assert.equal(f.seen.filter(event => event === "close").length, 1);
  assert.equal(f.seen.filter(event => event === "dispose").length, 1);
  assert.ok(!f.seen.includes("unbind input"));
});
