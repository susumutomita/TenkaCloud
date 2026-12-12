import assert from "node:assert/strict";
import test from "node:test";
import { attachSerialDisplay, mountSerialTerminal } from "./serial-display.mjs";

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
  handle.stop();
  assert.equal(push, undefined);
});

test("direct terminal sends keyboard bytes, receives the guest prompt, and detaches", (t) => {
  const frames = [];
  const sent = [];
  const written = [];
  let data;
  let output;
  let focusCount = 0;
  let fitCount = 0;
  let onResize;
  const detached = new Set();
  function detach(name) { detached.add(name); }
  const globals = {
    requestAnimationFrame(callback) { return frames.push(callback); },
    cancelAnimationFrame() { detach("frame"); },
    ResizeObserver: class {
      constructor(callback) { onResize = callback; }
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
  const screen = { clientWidth: 0, clientHeight: 0 };
  const host = {
    append(node) { assert.equal(node, screen); },
    setAttribute(name) { assert.equal(name, "aria-label"); },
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
  class FitAddon { fit() { fitCount++; } }
  class Terminal {
    loadAddon(addon) { assert.ok(addon instanceof FitAddon); }
    open(mounted) { assert.equal(mounted, screen); }
    onData(listener) { data = listener; return { dispose() { detach("data"); } }; }
    write(bytes) { written.push(new TextDecoder().decode(bytes)); }
    focus() { focusCount++; }
    dispose() { detach("terminal"); }
  }
  const elements = [host, screen];
  const terminal = mountSerialTerminal(
    { createElement: () => elements.shift() }, vm, { before(node) { assert.equal(node, host); } }, Terminal, FitAddon,
  );
  assert.equal(screen.className, "practice-tty-screen");
  onResize();
  assert.equal(fitCount, 0, "do not resize while the panel is hidden");
  screen.clientWidth = 320;
  screen.clientHeight = 165;
  onResize();
  assert.equal(fitCount, 1, "fit to the inner screen, excluding the pane's padding");
  assert.equal(focusCount, 0, "mounting must not steal keyboard focus");
  terminal.focus();
  assert.equal(focusCount, 1, "the explicit open action can focus the terminal");
  for (const input of ["pwd", "\r", "printf test | cat", "\r", "\x1b[A", "\x03", "温度"]) data(input);
  assert.deepEqual(sent, ["\n", "pwd", "\r", "printf test | cat", "\r", "\x1b[A", "\x03",
    String.fromCharCode(...new TextEncoder().encode("温度"))]);
  for (const byte of new TextEncoder().encode("温度\r\n~% ")) output(byte);
  assert.equal(frames.length, 1);
  frames.shift()();
  assert.deepEqual(written, ["温度\r\n~% "]);
  output(65);
  terminal.stop();
  assert.deepEqual([...detached].sort(), ["data", "frame", "host", "output", "resize", "terminal"]);
});
