import assert from "node:assert/strict";
import test from "node:test";
import { beginnerStep } from "./web/beginner-guide.js";
import { fresh, inspect, LIMIT, TICK_MS } from "./web/engine.js";
import { investigationRecords, newLab, preserveInvestigation } from "./web/lab-workflow.js";
import { byTime, logEntries, operationEntries } from "./web/log-entries.js";
import { DONE_HINT, hintedSelectors, nextHint, swapHintCount, WAITING_HINT } from "./web/next-hint.js";
import { advanceGame } from "./web/player.js";
import { setpointRows } from "./web/setpoint-history.js";

const clicks = (lab, ui, act, state) => ({
  "#sendCold": () => act("local-cool"),
  "[data-read-log='cat logs/app.log']": () => { lab.app = true; },
  "[data-read-log='cat logs/aws-changes.log']": () => { lab.ops = true; },
  "#awsEvidence": () => { const evt = state().checkpoints.find((row) => row.stage === "automation"); assert.equal(preserveInvestigation(lab, investigationRecords(evt), "b", evt.t), true); },
  "#mapCloud": () => { ui.consoleOpen = true; },
  "#labLogin": () => { lab.login = true; },
  "#editApp": () => { ui.editorOpen = true; },
  "#chooseBound": () => { ui.sourceReady = true; },
  "#deployFile": () => { act("app-fix"); ui.editorOpen = false; },
  "[data-act='bucket-private']": () => act("bucket-private"),
  "#iamPanel": () => act("ops-fix"),
  "[data-act='check']": () => act("check"),
});

function playGuided(observe) {
  let s = advanceGame(fresh(), "start");
  const lab = newLab(), ui = { consoleOpen: false, editorOpen: false, sourceReady: false };
  const act = (name) => { s = advanceGame(s, name); };
  const press = clicks(lab, ui, act, () => s);
  const hints = [];
  for (let n = 0; n < LIMIT && s.phase === "running"; n++) {
    const step = beginnerStep(s, lab, ui);
    hints.push(nextHint(step, s));
    if (step) press[step[0]]();
    else act("tick");
    observe?.(s);
  }
  return { s, hints };
}

test("every guided step has its own plain sentence", () => {
  const { hints } = playGuided();
  const stepHints = hints.filter((h) => h !== WAITING_HINT && h !== DONE_HINT);
  const distinct = new Set(stepHints.map((h) => h.text)).size;
  assert.equal(distinct, hintedSelectors().length + swapHintCount(), "a swapped Lambda gets its own wording");
  for (const { text, why } of stepHints) {
    assert.ok(text.indexOf("」") > text.indexOf("「") + 1, `hint names no control: ${text}`);
    assert.match(text, /「(?:冷蔵庫|ログ|AWS)」タブ|画面上の温度表示/, `hint without a place: ${text}`);
    assert.ok(why.startsWith("なぜ：") && why.endsWith("から。"), `hint without a reason: ${text}`);
  }
});

test("the hint never goes blank: no step means wait, a finished repair means done", () => {
  const s = advanceGame(fresh(), "start");
  assert.equal(nextHint(null, s), WAITING_HINT);
  assert.match(WAITING_HINT.text, /「ログ」タブ.*見張/);
  assert.equal(nextHint(["#unknown", "x"], s), WAITING_HINT);
  assert.equal(nextHint(["#sendCold", "x"], { ...s, verified: true }), DONE_HINT);
});

test("the engine records who changed the setpoint and when, skipping no-op writes", () => {
  const { s } = playGuided();
  const [first, second] = s.setpoints;
  assert.deepEqual(first, { t: 0, from: 4, to: 70, by: "unknown" });
  assert.deepEqual({ from: second.from, to: second.to, by: second.by }, { from: 70, to: 4, by: "you" });
  assert.ok(s.setpoints.some((entry, i) => i > 1 && entry.by === "unknown"), "the recurrence is recorded");
  for (const entry of s.setpoints) assert.notEqual(entry.from, entry.to);
  for (let i = 1; i < s.setpoints.length; i++) {
    assert.equal(s.setpoints[i].from, s.setpoints[i - 1].to);
    assert.ok(s.setpoints[i].t >= s.setpoints[i - 1].t);
  }
});

test("history rows name the operator without revealing the attacker", () => {
  const rows = setpointRows(
    [
      { t: 0, from: 4, to: 70, by: "unknown" },
      { t: 3, from: 70, to: 4, by: "you" },
      { t: 5, from: 4, to: 70, by: "someone-new" },
      { t: 6, from: 70, to: 4, by: "cloud" },
    ],
    (t) => `T${t}`,
  );
  assert.deepEqual(rows.map((r) => [r.time, r.from, r.to, r.unsafe]), [
    ["T0", "4℃", "70℃", true],
    ["T3", "70℃", "4℃", false],
    ["T5", "4℃", "70℃", true],
    ["T6", "70℃", "4℃", false],
  ]);
  assert.match(rows[0].actor, /誰か/);
  assert.match(rows[1].actor, /あなた/);
  assert.match(rows[2].actor, /誰か/);
  assert.doesNotMatch(rows.map((r) => r.actor).join(), /閲覧担当|運用|Lambda|管理アプリ/);
  assert.deepEqual(setpointRows([], String), []);
});

test("log rows become time-stamped entries; untimed notes are left out", () => {
  assert.deepEqual(
    logEntries([
      "開店準備｜厨房担当｜4℃に設定",
      "EVT-09 00:16｜閲覧担当｜70℃の指示｜本体に反映",
      "EVT-x 00:16｜broken",
      "",
    ]),
    [{ time: "00:16", text: "閲覧担当　70℃の指示　本体に反映", attack: null }],
  );
  assert.deepEqual(logEntries([]), []);
});

test("attack rows are flagged with a plain reason; ordinary rows are not", () => {
  const [sqli, drift, normal] = logEntries([
    "EVT-00 00:00｜データベース｜SQLインジェクションを検知（入力は非表示）｜在庫検索なのに設定を更新：4℃ → 70℃",
    "EVT-50 01:30｜Lambdaの再更新｜流出したIAMアクセスキー｜Lambdaが修正前に戻り、SQLインジェクションが再発",
    "EVT-00 00:00｜管理アプリ｜在庫検索 → app/query.js",
  ]);
  assert.match(sqli.attack, /入力欄.*命令.*書き換え/);
  assert.match(drift.attack, /アクセスキーが流出.*SQLインジェクションが再発/);
  assert.equal(normal.attack, null);
});

test("every attack the guided game logs is explained", () => {
  const flagged = new Set();
  playGuided((s) => {
    for (const kind of ["app", "ops"])
      for (const entry of logEntries(inspect(s, kind)))
        if (/SQLインジェクション|Lambdaが修正前に戻り/.test(entry.text)) {
          assert.ok(entry.attack, entry.text);
          flagged.add(entry.text.includes("Lambdaの再更新") ? "lambda" : "sqli");
        }
  });
  assert.deepEqual([...flagged].sort(), ["lambda", "sqli"]);
});

test("every change by someone unknown has a log line at the same time", () => {
  const clockOf = (t) => {
    const sec = Math.floor((t * TICK_MS) / 1000);
    return `${String(Math.floor(sec / 60)).padStart(2, "0")}:${String(sec % 60).padStart(2, "0")}`;
  };
  const seeds = [1, 2, 3, 5, 7];
  for (const seed of seeds) {
    let s = advanceGame(fresh(), "start");
    for (let n = 0; n < LIMIT && s.phase === "running"; n++) {
      s = advanceGame(s, (n * seed) % 4 === 0 ? "local-cool" : "tick");
      const logged = new Set(
        [...logEntries(inspect(s, "app")), ...logEntries(inspect(s, "ops"))].map((e) => e.time),
      );
      for (const change of s.setpoints.filter((entry) => entry.by === "unknown"))
        assert.ok(logged.has(clockOf(change.t)), `seed ${seed}: no log line at ${clockOf(change.t)}`);
    }
  }
});

test("the player's AWS actions are listed as their own, and unknown actions are dropped", () => {
  const mine = operationEntries(
    [
      { t: 3, action: "login" },
      { t: 5, action: "app-fix" },
      { t: 7, action: "tick" },
    ],
    (t) => `00:0${t}`,
  );
  assert.deepEqual(
    mine.map((e) => [e.time, e.text, e.mine]),
    [
      ["00:03", "あなた　演習用のAWSにログイン", true],
      ["00:05", "あなた　アプリの修正版を反映", true],
    ],
  );
  assert.deepEqual(operationEntries([], String), []);
});

test("recorded events and the player's actions merge in time order, recorded first on a tie", () => {
  const recorded = [
    { time: "00:00", text: "a" },
    { time: "00:05", text: "b" },
  ];
  const mine = [
    { time: "00:03", text: "x" },
    { time: "00:05", text: "y" },
    { time: "01:00", text: "z" },
  ];
  assert.deepEqual(byTime(recorded, mine).map((e) => e.text), ["a", "x", "b", "y", "z"]);
  assert.deepEqual(byTime([], []), []);
  assert.deepEqual(byTime(recorded, []), recorded);
});

test("pressing complete too early records why; finishing records success", () => {
  let s = advanceGame(fresh(), "start");
  s = advanceGame(s, "check");
  assert.equal(s.checkResult.count, 1);
  assert.equal(s.checkResult.ok, false);
  assert.match(s.checkResult.reason, /まだ途中です/);
  assert.doesNotMatch(s.checkResult.reason, /S3/, "the first round does not spoil the S3 leak");
  s = advanceGame(s, "check");
  assert.equal(s.checkResult.count, 2, "a repeated press is still reported");
  const { s: done } = playGuided();
  assert.equal(done.checkResult.ok, true);
  assert.equal(advanceGame(fresh(), "check").checkResult, undefined, "no result outside a round");
});

test("after the Lambda is swapped, the hints say the code is intact and redeploying restores it", () => {
  const drifted = { ...fresh(), phase: "running", lambdaDrift: true };
  const open = nextHint(["#editApp", ""], drifted);
  const deploy = nextHint(["#deployFile", ""], drifted);
  assert.match(open.text, /「AWS」タブ/);
  assert.match(deploy.text, /すり替えられたLambda/);
  assert.match(deploy.why, /^なぜ：.*から。$/);
  const fixedFirstTime = nextHint(["#deployFile", ""], { ...drifted, lambdaDrift: false });
  assert.doesNotMatch(fixedFirstTime.text, /すり替え/);
  assert.equal(nextHint(["#chooseBound", ""], drifted).text, nextHint(["#chooseBound", ""], { ...drifted, lambdaDrift: false }).text);
});

test("English guidance covers all beginner branches, including waiting and Lambda restoration", () => {
  for (const selector of [...hintedSelectors(), null]) {
    const step = selector ? [selector, ""] : null;
    for (const lambdaDrift of [false, true]) {
      const s = { ...fresh(), lambdaDrift };
      const en = nextHint(step, s, "en");
      const ja = nextHint(step, s, "ja");
      assert.doesNotMatch(en.text + en.why, /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u);
      assert.match(en.why, /^Why: /);
      assert.match(ja.why, /^なぜ：/);
      if (selector) assert.notDeepEqual(en, nextHint(null, s, "en"), selector);
    }
  }
  assert.match(nextHint(["#sendCold"], fresh(), "en").text, /Set the refrigerator to 4°C/);
  assert.match(nextHint(null, { ...fresh(), verified: true }, "en").text, /Recovery is complete/);
});

test("English logs localize the request, rollback, and recovery operations", () => {
  const { s } = playGuided();
  const isJapanese = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u;
  const rows = ["app", "ops"].flatMap((kind) => inspect(s, kind, "en"));
  assert.ok(rows.every((row) => !isJapanese.test(row)));
  assert.match(rows.join("\n"), /An IAM access key was exposed in a public S3 bucket/);
  assert.match(rows.join("\n"), /Lambda rolled back; SQL injection returned/);
  const entries = logEntries(rows, "en");
  assert.match(entries.find((entry) => entry.text.includes("rolled back")).attack, /original vulnerability/);
  const [key] = operationEntries([{ t: 8, action: "ops-fix" }], () => "00:14", "en");
  assert.match(key.text, /Deactivated the exposed IAM access key/);
});
