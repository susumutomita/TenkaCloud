import assert from "node:assert/strict";
import test from "node:test";
import { practiceGuide } from "./web/practice-guide.js";

test("practice begins with the same incident and points to the real terminal", () => {
  assert.equal(practiceGuide({ phase: "idle", target: 70 }), null);
  const cue = practiceGuide({ phase: "running", target: 70 });
  assert.equal(cue.showTerminal, true);
  assert.match(cue.text, /「ターミナル」.*冷蔵庫/);
});

test("observed cooling changes the cue, not the selected panel or the score", () => {
  const cool = { phase: "running", target: 4, appPolicy: "legacy" };
  assert.deepEqual(practiceGuide(cool), {
    showTerminal: false,
    text: "冷却中。設定が変わった原因を「ターミナル」で調べよう。",
  });
  assert.match(practiceGuide({ ...cool, appPolicy: "restricted" }).text, /「AWS」/);
  assert.ok(practiceGuide({ ...cool, target: 70 }).showTerminal);
  assert.equal(practiceGuide({ ...cool, phase: "win" }), null);
});
