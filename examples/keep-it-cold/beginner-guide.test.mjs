import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import { beginnerStep } from "./web/beginner-guide.js";
import { fresh, LIMIT } from "./web/engine.js";
import { investigationRecords, newLab, preserveInvestigation } from "./web/lab-workflow.js";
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
    "#awsEvidence": () => { const evt = s.checkpoints.find((row) => row.stage === "automation"); assert.equal(preserveInvestigation(lab, investigationRecords(evt), "b", evt.t), true); },
    "#mapCloud": () => { ui.consoleOpen = true; },
    "#labLogin": () => { lab.login = true; },
    "#editApp": () => { ui.editorOpen = true; },
    "#chooseBound": () => { ui.sourceReady = true; },
    "#deployFile": () => { act("app-fix"); ui.editorOpen = false; },
    "[data-act='bucket-private']": () => act("bucket-private"),
    "#iamPanel": () => act("ops-fix"),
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
  assert.ok(steps.includes("#iamPanel"));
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

test("the one cooling control sits beside the setpoint, and the readout burns while unsafe", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.doesNotMatch(markup, /光るボタンを押して/);
  const readout = markup.slice(markup.indexOf('id="fridgeReadout"'), markup.indexOf('id="playDeck"'));
  const kitchen = markup.slice(markup.indexOf('id="kitchenHud"'), markup.indexOf('id="termPanel"'));
  assert.match(readout, /id="fridgeSetPoint"[\s\S]*id="sendCold"[^>]*>[\s\S]*4℃に戻す/);
  assert.doesNotMatch(kitchen, /id="sendCold"/);
  assert.equal(markup.match(/id="sendCold"/g)?.length, 1);
  assert.match(styles, /#arena\[data-first-cooling\] #sendCold\{[^}]*background:/);
  const theme = readFileSync(new URL("./web/theme.css", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  assert.doesNotMatch(styles + theme, /setpoint-blink/);
  assert.match(app, /q\("fridgeReadout"\)\.toggleAttribute\("data-burning", s\.phase === "running" && s\.target !== 4\)/);
  assert.match(theme, /#fridgeReadout\[data-burning\]::before \{[\s\S]*?animation: readout-flames/);
  assert.match(theme, /prefers-reduced-motion: reduce\) \{ #fridgeReadout\[data-burning\]::before, #fridgeReadout\[data-burning\]::after \{ animation: none; \}/);
});

test("first cooling hides only the map and restart, never the tabs or the kitchen", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.match(app, /const step = practiceMode \? null : guideStep\(\)/);
  assert.match(app, /const firstCooling = step\?\.\[0\] === "#sendCold" && !state\.localReset/);
  assert.match(app, /toggleAttribute\("data-first-cooling", firstCooling\)/);
  assert.match(app, /toggleAttribute\("data-first-investigation", firstInvestigation\)/);
  assert.match(app, /toggleAttribute\("data-before-recurrence", beforeRecurrence\)/);
  assert.match(styles, /#arena\[data-before-recurrence\] \.workspace\{display:none\}/);
  assert.match(styles, /#arena\[data-first-cooling\] :is\(#start,\.workspace\)\{display:none\}/);
  assert.doesNotMatch(styles, /data-first-cooling\][^{]*(?:#surfaceTabs|\.wallet-hud|\.kitchen-display)/);
});

test("the setpoint history lists every change without disclosing the source", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  assert.match(markup, /id="incidentRecord"[^>]*>\s*<ol id="setpointHistory">/);
  assert.match(app, /setpointRows\(state\.setpoints, clockAt, language\)/);
  assert.doesNotMatch(markup, /sourceClue|→ 🧊/);
  const record = app.slice(app.indexOf("function renderIncidentRecord"), app.indexOf("function renderNextHint"));
  assert.match(record, /renderLogFeedback\(selected\.dataset\.readLog === "cat logs\/app\.log"\)/);
  assert.doesNotMatch(record, /aria-pressed", "false"|actionFeedback\("logFeedback", ""\)/);
  assert.doesNotMatch(app, /actionFeedback\("logFeedback", ""\);\s*\}/);
  assert.match(app, /runCommand\(button\.dataset\.readLog, true\);[\s\S]*?renderLogFeedback/);
  assert.match(app, /isApp \? !repeated && lab\.app : repeated && lab\.ops/);
});

test("native controls stay in place and are disabled rather than hidden", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  assert.match(app, /q\("sendCold"\)\.hidden = !playing\(\);\s*q\("sendCold"\)\.disabled = !canCool/);
  assert.match(app, /q\("cloudControls"\)\.hidden = false/);
  assert.match(app, /login\.disabled = !playing\(\) \|\| lab\.login/);
  assert.match(app, /b\.hidden = false;\s*b\.disabled = actionDisabled\(b\.dataset\.act\)/);
  assert.match(app, /q\("cloudFile"\)\.hidden = false;\s*q\("cloudFile"\)\.disabled =/);
  assert.match(app, /q\("chooseBound"\)\.disabled = !practiceMode && sourceFixed/);
  assert.match(app, /q\("deployFile"\)\.disabled = !practiceMode && editOpen && !sourceFixed/);
  assert.doesNotMatch(app, /q\("deployFile"\)\.hidden/);
  assert.doesNotMatch(app, /q\("labSignIn"\)\.hidden|q\("cloudFile"\)\.hidden = [^f]/);
  assert.doesNotMatch(styles, /#cloudPanel button:disabled\{display:none\}|data-needs-containment|\[data-act=check\]:not\(\[data-guide-target\]\)/);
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
  assert.match(app, /q\("cloudFile"\)\.after\(q\("sourceWorkspace"\)\)/);
  assert.match(app, /setAttribute\("aria-expanded", String\(open\)\)/);
  assert.match(app, /q\("sourceWorkspace"\)\.hidden \? editSource\(\) : closeSource\(\)/);
  assert.doesNotMatch(styles, /#cloudFile\[data-edit-open\]/);
  const themeCss = readFileSync(new URL("./web/theme.css", import.meta.url), "utf8");
  assert.match(themeCss, /\.action-feedback\[data-tone=bad\] \{ display: flex;[^}]*background: #ffebe9/);
  assert.match(themeCss, /\.action-feedback\[data-tone=bad\]\[hidden\] \{ display: none; \}/);
  assert.match(app, /if \(!matchMedia\("\(prefers-reduced-motion: reduce\)"\)\.matches\)\s*notice\.animate\(ALERT_SHAKE_FRAMES/);
  assert.match(app, /button\.id === "cloudFile" \|\| button\.closest\("#sourceWorkspace"\)\) return;\s*if \(!q\("sourceWorkspace"\)\.hidden\) closeSource\(\);/);
  assert.match(markup, /id="incidentRecord"/);
  assert.match(markup, /data-read-log="cat logs\/app\.log"/);
  assert.match(markup, /data-read-log="cat logs\/aws-changes\.log"/);
});

test("the beginner tabs never change and the next step is always spelled out", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const styles = readFileSync(new URL("./web/style.css", import.meta.url), "utf8");
  const theme = readFileSync(new URL("./web/theme.css", import.meta.url), "utf8");
  const tabs = markup.slice(markup.indexOf('id="surfaceTabs"'), markup.indexOf('id="kitchenHud"'));
  assert.doesNotMatch(tabs, /\shidden[\s>]|newLogSignal/);
  assert.doesNotMatch(app, /tab\.hidden =|data-next|nextByZone/);
  assert.doesNotMatch(styles + theme, /#awsTab[,{]|data-next/);
  assert.match(markup, /id="nextHint"[^>]*role="status"[\s\S]*?次にやること[\s\S]*?id="nextHintText"[\s\S]*?id="nextHintWhy"/);
  assert.match(app, /const hint = nextHint\(step, state, language\);\s*tag\("nextHintText", hint\.text\);\s*tag\("nextHintWhy", hint\.why\)/);
  assert.match(theme, /#surfaceTabs \[data-guide-target\]:not\(\[aria-selected=true\]\) \{ box-shadow: inset/);
  assert.doesNotMatch(theme, /next-tab-glow|next-control-glow|first-cool-pulse/);
  assert.match(theme, /\[data-guide-target\]:focus-visible \{ outline:/);
  assert.match(theme, /prefers-reduced-motion: reduce\) \{ \.beginner-incident \.incident-figure \{ animation: none/);
  assert.doesNotMatch(markup + app, /fridgeFeedback/);
  assert.match(styles, /data-play-mode=beginner[^\n]*#mapCloud,#mapDevice,#mapThreat[^\n]*display:none/);
});

test("the two-stage debrief belongs to results and marks incidents not reached", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const outcome = markup.slice(markup.indexOf('<dialog id="roundResult"'));
  assert.match(outcome, /id="roundDebrief"[^>]* hidden/);
  assert.match(outcome, /アプリの脆弱性[\s\S]*インフラの脆弱性[\s\S]*応急処置/);
  assert.match(outcome, /データとして別に渡す[\s\S]*流出したアクセスキーを無効にし/);
  assert.match(outcome, /id="debriefNotReached"[^>]* hidden>今回は未到達/);
  const result = app.slice(app.indexOf("function showResult(s)"));
  assert.match(result, /q\("roundDebrief"\)\.hidden = practiceMode/);
  assert.match(result, /q\("debriefNotReached"\)\.hidden = s\.checkpoints\.some/);
});
