import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { mountPracticeTools } from "./shared-mounts.mjs";

test("practice mounts reuse the beginner terminal and cloud panel, not the HUD", () => {
  const markup=readFileSync(new URL("../web/index.html",import.meta.url),"utf8");
  const elements = {};
  function createElement() {
    return {
      children: [],
      querySelectorAll: () => [],
      setAttribute() { return undefined; },
      append(element) { this.children.push(element); },
    };
  }
  for(const m of markup.matchAll(/\bid="([^"]+)"/g))elements[m[1]]=createElement();
  const document={createElement,getElementById:(id)=>elements[id]};
  const view=mountPracticeTools(document);
  assert.equal(view.terminal.readOnly, true);
  assert.deepEqual(elements.termPanel.children,[view.terminal]);
  assert.deepEqual(elements.cloudPanel.children,[view.consoleRoot]);
  assert.equal(elements.cloudControls.hidden, true);
  assert.equal(elements.logFeedback.hidden, true);
  assert.equal(elements.incidentRecord.hidden, true);
  assert.equal(elements.sendCold.hidden, true);
  assert.equal(elements.editApp, undefined);
  assert.equal(elements.quickCloud, undefined);
  assert.equal(elements.world.hidden,undefined);
  assert.equal(elements.matchMetrics.hidden,undefined);
});

test("initialization refuses an incomplete shell before mutating it", () => {
  let written=false;
  const probe={set hidden(_){written=true;}};
  const document={getElementById:(id)=>id==="cloudPanel"?null:probe};
  assert.throws(()=>mountPracticeTools(document),/cloudPanel/);
  assert.equal(written,false);
});
