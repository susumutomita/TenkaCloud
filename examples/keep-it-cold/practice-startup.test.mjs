import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { showPracticeStartup } from "./web/practice-startup.js";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
const app = read("./web/app.js");
const runtime = read("./practice/shared-practice.mjs");

function element() {
  return {
    hidden: true,
    textContent: "",
    children: [],
    replaceChildren() {
      this.children.length = 0;
    },
    append(...children) {
      this.children.push(...children);
    },
    get firstElementChild() {
      return { remove: () => this.children.shift() };
    },
  };
}

test("the startup log shows bounded real events, elapsed time, and retry state", () => {
  const panel = element();
  const status = element();
  const time = element();
  const log = element();
  const fields = {
    practiceStartup: panel,
    practiceStartupStatus: status,
    practiceStartupTime: time,
    practiceStartupLog: log,
    practiceStartupSerial: element(),
  };
  let now = 0;
  let tick;
  let stopped = 0;
  const document = { getElementById: (id) => fields[id], createElement: element };
  const timers = {
    performance: { now: () => now },
    setInterval(callback) {
      tick = callback;
      return 1;
    },
    clearInterval() {
      stopped++;
    },
  };
  const show = () => showPracticeStartup(document, timers);

  const startup = show();
  assert.equal(panel.hidden, false);
  for (let i = 0; i < 6; i++) {
    now = i * 1000;
    startup.log(`event ${i}`, "waiting");
  }
  tick();
  assert.equal(time.textContent, "経過 0:05");
  assert.equal(status.textContent, "waiting");
  assert.equal(log.children.length, 5);
  assert.equal(log.children[0].children[1], "event 1");
  assert.equal(log.children[4].children[0].textContent, "0:05");
  startup.finish(false);
  assert.equal(panel.hidden, false);
  assert.equal(stopped, 1);
  const retry = show();
  assert.equal(log.children.length, 0);
  assert.equal(time.textContent, "経過 0:00");
  retry.finish(true);
  assert.equal(panel.hidden, true);
  assert.equal(stopped, 2);
});

test("the runtime reports only fixed, recognised startup milestones", () => {
  for (const [name, ja, en] of [
    ["PRACTICE_ASSETS_COPIED", "演習ファイルの準備が完了", "Exercise files are ready"],
    ["PRACTICE_SIM_WAIT", "シミュレーターの応答を再確認", "Checking the simulator again"],
    ["PRACTICE_SIM_RESPONDED", "シミュレーターの応答を確認", "Simulator responded"],
  ]) {
    assert.ok(runtime.includes(name));
    assert.ok(runtime.includes(`progress(say("${ja}", "${en}"),`));
  }
  assert.match(runtime, /i % 5/);
  assert.match(runtime, /tail -n 3 \/tmp\/health\.log/);
  assert.match(runtime, /startupPane\.append\(mounts\.terminal\)/);
  assert.match(runtime, /mountSerialTerminal[^\n]+bootOutput/);
  assert.match(app, /環境を立ち上げています/);
  assert.match(read("./web/index.html"), /id="practiceStartupStatus" role="status"/);
});

test("the retry dialog opens before the previous terminal is removed", () => {
  const retry = app.slice(app.indexOf("function returnToPracticeStart()"), app.indexOf("async function launchPractice("));
  assert.ok(retry.indexOf("openStory();") > retry.indexOf("if (result.open) result.close();"));
  assert.ok(retry.indexOf("practiceSession = undefined;") < retry.indexOf("render(fresh());"));
  assert.ok(retry.indexOf("render(fresh());") < retry.indexOf("openStory();"));
  // The dialog does not wait for the old guest. The next start does.
  assert.doesNotMatch(retry, /await/);
  const launch = app.slice(app.indexOf("async function launchPractice("), app.indexOf("function applyPracticeEvidence"));
  assert.ok(launch.indexOf("await stopping;") !== -1);
  assert.ok(launch.indexOf("await stopping;") < launch.indexOf("await runtime.startSharedPractice("));
  assert.match(launch, /catch\s*\(error\)\s*\{[\s\S]+?startup\.finish\(false\)/);
});

test("the recovery action belongs to the fridge panel, not the embedded console", () => {
  const html = read("./web/index.html");
  assert.ok(html.indexOf('id="kitchenHud"') < html.indexOf('id="practiceRecoveryActions"'));
  assert.ok(html.indexOf('id="practiceRecoveryActions"') < html.indexOf('id="cloudPanel"'));
  assert.match(runtime, /mounts\.recovery\.append\(verifyButton,status\)/);
  assert.doesNotMatch(runtime, /consoleRoot\.after\(verifyButton/);
});
