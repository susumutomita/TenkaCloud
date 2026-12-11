import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";
import { consoleRequest } from "./console-mailbox.mjs";

const base = new URL("./shared-practice.mjs", import.meta.url).href;
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (context.parentURL === base && specifier === "./libv86.mjs")
      return { url: "data:text/javascript,export const V86 = null", shortCircuit: true };
    if (context.parentURL === base && specifier === "./console-ui.js")
      return { url: "data:text/javascript,export const mountPracticeConsole = null", shortCircuit: true };
    return nextResolve(specifier, context);
  },
});
const { mountPracticeConsoleNavigation } = await import("./shared-practice.mjs");
hooks.deregister();

function element() {
  return {
    children: [], hidden: false, events: {}, focused: false,
    append(...nodes) { this.children.push(...nodes); },
    addEventListener(type, listener) { this.events[type] = listener; },
    click() { this.events.click(); },
    focus() { this.focused = true; },
  };
}

test("returning home while Lambda lists functions leaves the issued read running", async () => {
  let resume, waiting, response, mounted = 0, unmounted = 0, writes = 0;
  const dispatched = new Promise(resolve => { waiting = resolve; });
  const reply = { Functions: [] };
  let ready = false;
  const request = consoleRequest({
    async create_file() { writes++; },
    async read_file() {
      if (!ready) throw new Error("File not found");
      return new TextEncoder().encode(JSON.stringify({ status: 200, body: reply }));
    },
  }, { now: () => 0, wait: () => new Promise(resolve => {
    resume = () => { ready = true; resolve(); };
    waiting();
  }) });
  const list = "/2015-03-31/functions";
  const container = element();
  const destroy = mountPracticeConsoleNavigation({ createElement: element }, container, content => {
    mounted++;
    const controller = new AbortController();
    response = request(list, { signal: controller.signal }).then(x => x, error => error);
    content.draft = "editing";
    return () => { unmounted++; controller.abort(); };
  });
  const [home, back, content] = container.children;
  const lambda = home.children[1];
  lambda.click();
  const initial = response;
  await dispatched;
  back.click();
  resume();
  const settled = await initial;
  if (settled instanceof Error) throw settled;
  assert.deepEqual(await settled.json(), reply);
  assert.equal(home.hidden, false);
  assert.equal(back.hidden, true);
  assert.equal(content.hidden, true);
  lambda.click();
  assert.equal(content.hidden, false);
  assert.equal(content.draft, "editing");
  assert.equal(mounted, 1);
  assert.equal(unmounted, 0);
  assert.equal(writes, 1);
  assert.deepEqual(await (await request(list)).json(), reply);
  destroy();
  assert.equal(unmounted, 1);
});
