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
  for (const id of ["sendCold", "mapCloud", "mapDevice", "mapThreat"]) {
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

test("the readout is passive and the kitchen owns the one cooling control", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.doesNotMatch(markup, /光るボタンを押して/);
  const readout = markup.slice(markup.indexOf('id="fridgeReadout"'), markup.indexOf('id="playDeck"'));
  const kitchen = markup.slice(markup.indexOf('id="kitchenHud"'), markup.indexOf('id="termPanel"'));
  assert.doesNotMatch(readout, /<button/);
  assert.match(kitchen, /id="sendCold"[^>]*>[\s\S]*4℃に戻す/);
  assert.equal(markup.match(/id="sendCold"/g)?.length, 1);
  assert.match(styles, /#arena\[data-first-cooling\] #sendCold\{[^}]*background:/);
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
  assert.match(styles, /#arena\[data-first-cooling\] :is\(#surfaceTabs,#start,\.workspace,\.wallet-hud\)\{display:none\}/);
});

test("the incident summary shows what changed without disclosing the source", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  assert.match(markup, /id="incidentRecord"[\s\S]*?4℃ [\s\S]*?70℃/);
  assert.doesNotMatch(markup, /sourceClue|→ 🧊/);
  assert.match(app, /function renderIncidentRecord[\s\S]*?record\.dataset\.incident !== incidentKey/);
  assert.match(app, /runCommand\(button\.dataset\.readLog, true\);[\s\S]*?renderLogFeedback/);
  assert.match(app, /isApp \? !repeated && lab\.app : repeated && lab\.ops/);
});

test("native control ownership works without a flashing proxy button", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  assert.match(app, /q\("sendCold"\)\.hidden = !canCool/);
  assert.match(app, /selector === "#mapCloud"\) return q\("awsTab"\)/);
  assert.match(app, /return surfaceTabs\.find\(\(tab\) => tab\.getAttribute\("aria-controls"\) === panel\.id\)/);
  assert.match(app, /target\?\.setAttribute\("data-guide-target", ""\)/);
  assert.doesNotMatch(app, /control\.click\(\)|guidedAction|data-guide-cue/);
});

test("beginner logs have investigation controls only and code repair stays in AWS", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  const logs = markup.slice(markup.indexOf('id="termPanel"'), markup.indexOf('id="cloudPanel"'));
  assert.doesNotMatch(logs, /id="(?:sendCold|editApp|quickCloud)"/);
  assert.match(styles, /data-play-mode=beginner[^\n]*\.terminal-guide[^\n]*#commandToggle[^\n]*display:none/);
  assert.match(app, /q\("cloudControls"\)\.append\(q\("sourceWorkspace"\)\)/);
  assert.match(markup, /id="incidentRecord"/);
  assert.match(markup, /data-read-log="cat logs\/app\.log"/);
  assert.match(markup, /data-read-log="cat logs\/aws-changes\.log"/);
});

test("the beginner presents one alternate zone and avoids duplicate map navigation", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.match(app, /tab\.hidden = tab !== active && tab\.dataset\.surface !== nextByZone\[selection\]/);
  assert.match(styles, /data-play-mode=beginner[^\n]*#mapCloud,#mapDevice,#mapThreat[^\n]*display:none/);
  assert.match(styles, /data-needs-containment[^\n]*#cloudFile\{display:none\}/);
});

test("the two-stage debrief belongs to results and marks incidents not reached", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const outcome = markup.slice(markup.indexOf('<dialog id="roundResult"'));
  assert.match(outcome, /id="roundDebrief"[^>]* hidden/);
  assert.match(outcome, /アプリの履歴[\s\S]*AWSの履歴[\s\S]*応急処置/);
  assert.match(outcome, /id="debriefNotReached"[^>]* hidden>今回は未到達/);
  const result = app.slice(app.indexOf("function showResult(s)"));
  assert.match(result, /q\("roundDebrief"\)\.hidden = practiceMode/);
  assert.match(result, /q\("debriefNotReached"\)\.hidden = s\.checkpoints\.some/);
});
