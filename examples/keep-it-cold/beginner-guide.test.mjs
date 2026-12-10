import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import { beginnerStep } from "./web/beginner-guide.js";
import { fresh, LIMIT } from "./web/engine.js";
import { newLab } from "./web/lab-workflow.js";
import { advanceGame } from "./web/player.js";
import { roundSummary } from "./web/outcome.js";

test("guided controls cover both rounds without text entry or a scoring shortcut", () => {
  let s = advanceGame(fresh(), "start");
  const lab = newLab(), ui = { consoleOpen: false, editorOpen: false, sourceReady: false };
  const steps = [];
  const act = (name) => { s = advanceGame(s, name); };
  const clicks = {
    "#sendCold": () => act("local-cool"),
    "[data-read-log='cat logs/app.log']": () => { lab.app = true; },
    "[data-read-log='cat logs/aws-changes.log']": () => { lab.ops = true; },
    "#mapCloud": () => { ui.consoleOpen = true; },
    "#labLogin": () => { lab.login = true; },
    "#editApp": () => { ui.editorOpen = true; },
    "#chooseBound": () => { ui.sourceReady = true; },
    "#deployFile": () => { act("app-fix"); ui.editorOpen = false; },
    "[data-act='bucket-private']": () => act("bucket-private"),
    "#fixOps": () => act("ops-fix"),
    "[data-act='check']": () => act("check"),
  };
  for (let n = 0; n < LIMIT && s.phase === "running"; n++) {
    const step = beginnerStep(s, lab, ui);
    if (!step) { act("tick"); continue; }
    steps.push(step[0]);
    clicks[step[0]]();
  }
  assert.equal(s.phase, "win", steps.join(" -> "));
  assert.equal(roundSummary(s).points, 100);
  assert.equal(steps.filter((x) => x === "#deployFile").length, 2);
  assert.ok(steps.includes("#fixOps"));
  assert.equal(beginnerStep(s, lab, ui), null);
});

test("the three tabs select panels inside the same play deck", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const deck = markup.slice(markup.indexOf('id="playDeck"'), markup.indexOf('class="workspace"'));
  assert.match(deck, /role="tablist"/);
  for (const [tab, panel] of [["fridgeTab", "kitchenHud"], ["logsTab", "termPanel"], ["awsTab", "cloudPanel"]]) {
    assert.match(deck, new RegExp(`<button id="${tab}"[^>]*role="tab" aria-controls="${panel}"`));
    assert.match(deck, new RegExp(`id="${panel}"[^>]*role="tabpanel" aria-labelledby="${tab}"`));
  }
  assert.match(markup, /id="beginnerAction" hidden/);
  for (const id of ["guidedAction", "mapCloud", "mapDevice", "mapThreat"]) {
    assert.match(markup, new RegExp(`id="${id}"`));
  }
});

test("the start briefing is separate from the idle terminal and game clock", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  assert.match(markup, /<dialog id="openingStory" aria-labelledby="openingTitle" aria-describedby="openingDescription">/);
  assert.match(markup, /id="startStory"[^>]*>冷蔵庫を見に行く/);
  assert.match(markup, /id="playDeck" class="play-deck" hidden/);
  assert.match(markup, /id="matchMetrics" hidden/);
});

test("the temperature panel contains the emphasized cooling control without a written cue", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.doesNotMatch(markup, /光るボタンを押して/);
  assert.match(markup, /id="fridgeReadout"[\s\S]*id="guidedAction"[\s\S]*id="guideIcon"[\s\S]*id="guideLabel"[\s\S]*<\/section>\s*<div id="playDeck"/);
  assert.match(styles, /#arena\[data-first-cooling\] #guidedAction\{[^}]*background:/);
  assert.match(styles, /(?:^|\n)#guidedAction\{[^}]*box-shadow:/);
  assert.match(styles, /@media\(prefers-reduced-motion:no-preference\)\{#guidedAction\{animation:/);
});

test("first cooling hides competing actions only before the guided recovery", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.match(app, /const step = practiceMode \? null : guideStep\(\)/);
  assert.match(app, /const firstCooling = step\?\.\[0\] === "#sendCold" && !state\.localReset/);
  assert.match(app, /toggleAttribute\("data-first-cooling", firstCooling\)/);
  assert.match(app, /toggleAttribute\("data-first-investigation", firstInvestigation\)/);
  assert.match(app, /toggleAttribute\("data-before-recurrence", beforeRecurrence\)/);
  assert.match(styles, /#arena\[data-before-recurrence\] \.workspace\{display:none\}/);
  assert.match(styles, /#arena\[data-first-cooling\] :is\(#surfaceTabs,#coolTerminal,#start,\.workspace,\.wallet-hud\)\{display:none\}/);
});
