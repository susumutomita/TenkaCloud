import assert from "node:assert/strict";
import test from "node:test";
import { attachSerialDisplay } from "./serial-display.mjs";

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
