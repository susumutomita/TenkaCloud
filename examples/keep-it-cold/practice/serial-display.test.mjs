import assert from "node:assert/strict";
import test from "node:test";
import { attachSerialDisplay, mountSerialTerminal, withoutStartupMarkers } from "./serial-display.mjs";

test("serial displays fragmented Japanese UTF-8 and clears bootstrap output", () => {
  let push;
  const callbacks = [];
  const vm = {
    add_listener(_, callback) { push = callback; },
    remove_listener(_, callback) {
      assert.equal(callback, push);
      push = undefined;
    },
  };
  const display = { value: "", scrollTop: 0, scrollHeight: 33 };
  const handle = attachSerialDisplay(vm, display, (callback) => callbacks.push(callback));
  for (const byte of new TextEncoder().encode("設定温度: 4℃")) push(byte);
  assert.equal(callbacks.length, 1);
  callbacks.shift()();
  assert.equal(display.value, "設定温度: 4℃");
  assert.equal(display.scrollTop, 33);
  handle.clear();
  assert.equal(display.value, "");
  for (const byte of new TextEncoder().encode("最終行")) push(byte);
  assert.equal(handle.stop(), "最終行");
  assert.equal(display.value, "最終行");
  callbacks.shift()();
  assert.equal(push, undefined);
});

test("direct terminal sends keyboard bytes, receives the guest prompt, and detaches", (t) => {
  const frames = [];
  const sent = [];
  const written = [];
  let data;
  let output;
  const detached = new Set();
  const screen = { clientWidth: 640, clientHeight: 190 };
  let focused = false;
  let resized;
  let fits = 0;
  function detach(name) { detached.add(name); }
  const globals = {
    requestAnimationFrame(callback) { return frames.push(callback); },
    cancelAnimationFrame() { detach("frame"); },
    ResizeObserver: class {
      constructor(callback) { resized = callback; }
      observe(node) { assert.equal(node, screen); }
      disconnect() { detach("resize"); }
    },
  };
  for (const [key, value] of Object.entries(globals)) {
    const previous = globalThis[key];
    t.after(() => {
      if (previous === undefined) Reflect.deleteProperty(globalThis, key);
      else globalThis[key] = previous;
    });
    globalThis[key] = value;
  }
  const host = {
    setAttribute(name) { assert.equal(name, "aria-label"); },
    append(node) { assert.equal(node, screen); },
    addEventListener(event) { assert.equal(event, "pointerup"); },
    remove() { detach("host"); },
  };
  const vm = {
    serial0_send(value) { sent.push(value); },
    add_listener(event, listener) {
      assert.equal(event, "serial0-output-byte");
      output = listener;
    },
    remove_listener(_, listener) {
      assert.equal(listener, output);
      detach("output");
    },
  };
  class FitAddon { fit() { fits++; } }
  class Terminal {
    loadAddon(addon) { assert.ok(addon instanceof FitAddon); }
    open(mounted) { assert.equal(mounted, screen); }
    focus() { focused = true; }
    onData(listener) { data = listener; return { dispose() { detach("data"); } }; }
    write(bytes) { written.push(new TextDecoder().decode(bytes)); }
    dispose() { detach("terminal"); }
  }
  const terminal = mountSerialTerminal(
    { createElement: () => typeof host.className === "string" ? screen : host },
    vm, { before(node) { assert.equal(node, host); } }, Terminal, FitAddon,
    undefined, "Linux booted\r\n",
  );
  assert.equal(focused, false);
  terminal.focus();
  assert.equal(focused, true);
  resized();
  assert.equal(fits, 1);
  screen.clientHeight = 0;
  resized();
  assert.equal(fits, 1);
  for (const input of ["pwd", "\r", "printf test | cat", "\r", "\x1b[A", "\x03", "温度"]) data(input);
  assert.deepEqual(sent, ["\n", "pwd", "\r", "printf test | cat", "\r", "\x1b[A", "\x03",
    String.fromCharCode(...new TextEncoder().encode("温度"))]);
  for (const byte of new TextEncoder().encode("温度\r\n~% ")) output(byte);
  assert.equal(frames.length, 1);
  frames.shift()();
  assert.deepEqual(written, ["Linux booted\r\n", "温度\r\n~% "]);
  output(65);
  terminal.stop();
  assert.deepEqual([...detached].sort(), ["data", "frame", "host", "output", "resize", "terminal"]);
});

test("startup markers never reach the player's transcript", () => {
  let push;
  const vm = {
    add_listener(_, callback) { push = callback; },
    remove_listener() { push = undefined; },
  };
  const display = { value: "", scrollTop: 0, scrollHeight: 0 };
  const handle = attachSerialDisplay(vm, display, (callback) => callback());
  const lines = "guest health: 200\r\n\r\nPRACTICE_SIM_RESPONDED\r\nTraining fixtures ready\r\n\r\nPRACTICE_TOOLS_READY\r\n~% ";
  for (const byte of new TextEncoder().encode(lines)) {
    push(byte);
    assert.doesNotMatch(display.value, /PRACTICE_/);
  }
  assert.equal(handle.stop(), "guest health: 200\r\nTraining fixtures ready\r\n~% ");
  assert.equal(handle.stop(), display.value);
  // Only the boot script's own whole-line markers are removed.
  assert.equal(withoutStartupMarkers("echo PRACTICE_X\r\n"), "echo PRACTICE_X\r\n");
});
