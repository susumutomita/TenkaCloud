import assert from "node:assert/strict";
import test from "node:test";
import { mountTerminalDock } from "./web/terminal-dock.js";

test("hover opens without stealing focus; activation focuses the same terminal", () => {
  const trigger = Object.assign(new EventTarget(), {
    hidden: true,
    focus: () => events.push("launcher"),
    setAttribute: (name, value) => attrs.set(name, value),
  });
  const dismiss = new EventTarget();
  const attrs = new Map();
  const style = new Map();
  const events = [];
  const panel = { hidden: true, style: { setProperty: (key, value) => style.set(key, value) } };
  const viewport = Object.assign(new EventTarget(), { height: 500, offsetTop: 20 });
  const view = { visualViewport: viewport, innerHeight: 800, matchMedia: () => ({ matches: true }) };
  const dock = mountTerminalDock({
    panel,
    trigger,
    dismiss,
    view,
    focusTerminal: () => events.push("terminal"),
  });
  const enter = (pointerType) =>
    trigger.dispatchEvent(Object.assign(new Event("pointerenter"), { pointerType }));

  enter("mouse");
  assert.equal(panel.hidden, true);
  dock.setAvailable(true);
  enter("touch");
  assert.equal(panel.hidden, true);
  enter("mouse");
  assert.equal(panel.hidden, false);
  assert.equal(attrs.get("aria-expanded"), "true");
  assert.deepEqual(events, []);
  assert.equal(style.get("--terminal-bottom"), "280px");
  trigger.dispatchEvent(new Event("click"));
  assert.deepEqual(events, ["terminal"]);
  dismiss.dispatchEvent(new Event("click"));
  assert.equal(panel.hidden, true);
  assert.deepEqual(events, ["terminal", "launcher"]);
  assert.equal(attrs.get("aria-expanded"), "false");
  trigger.dispatchEvent(new Event("click"));
  assert.equal(panel.hidden, false);
  dock.setAvailable(false);
  assert.equal(trigger.hidden, true);
  assert.equal(panel.hidden, true);
});
