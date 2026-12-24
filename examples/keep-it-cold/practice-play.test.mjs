import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { JSDOM } from "jsdom";
import { practiceClaims, practiceTimeline } from "./web/practice-debrief.js";
import { hintStage, lastHintStage, reachedHintStage } from "./web/practice-hints.js";
import { mountPracticePlay } from "./web/practice-play.js";
import { recoveryReport } from "./web/practice-recovery.js";
import { practiceIncident } from "./web/visible-incident.js";

const incidentKey = "SIMK0123456789ABCDEF";
const otherKey = "SIMKFEDCBA9876543210";
const start = Date.UTC(2026, 11, 1, 3);
const event = (seconds, name, user, key, resource, requestParameters = {}) => ({
  EventId: String(seconds), EventName: name, Username: user, AccessKeyId: key,
  EventTime: start / 1000 + seconds, EventSource: "example.amazonaws.com",
  Resources: [{ ResourceName: resource }], CloudTrailEvent: JSON.stringify({ requestParameters }),
});
const setpointName = "/tc-keep-it-cold-defense-browser/setpoint";
const opened = { BlockPublicAcls: false, IgnorePublicAcls: true, BlockPublicPolicy: true, RestrictPublicBuckets: true };
const closed = { BlockPublicAcls: true, IgnorePublicAcls: true, BlockPublicPolicy: true, RestrictPublicBuckets: true };
const operations = "tc-keep-it-cold-operations";
const seeded = [
  event(-900, "UpdateFunctionCode20150331v2", "kitchen-release", "ASIAEXAMPLE", "controller"),
  event(-600, "PutBucketPublicAccessBlock", "kitchen-release", "ASIAEXAMPLE", "bucket", { PublicAccessBlockConfiguration: opened }),
  event(-90, "UpdateFunctionCode20150331v2", operations, incidentKey, "controller"),
  event(-80, "PutParameter", operations, incidentKey, setpointName),
  event(-30, "PutParameter", operations, otherKey, "/tc-keep-it-cold-defense-browser/operations-mode"),
];
const evidence = (change = {}, actions = []) => ({
  revision: "r1", setpoint: "70", mode: "maintenance", publicAccessBlock: opened, reportedKeyId: incidentKey,
  accessKeys: [{ id: incidentKey, status: "Active" }, { id: otherKey, status: "Active" }],
  app: { events: [
    { timestamp: start - 300_000, message: "[app] kitchen notice sent. Inventory search OK." },
    { timestamp: start - 80_000, message: "[training] setpoint changed to 70 C." },
  ] },
  changes: { events: [] },
  trail: { Events: [...seeded, ...actions].toReversed() },
  ...change,
});
const mine = (seconds, name, resource, request) =>
  event(seconds, name, "practice-session", "ASIAPLAYER", resource, request);
const verdict = (progress, detail = {}, target = 70) => ({
  target, revision: "r1",
  progress: { app: false, storage: false, permissions: false, kitchen: false, service: false, ...progress },
  detail: { telemetry: true, inventory: false, open: false, ...detail },
});

test("guidance names places and comparisons, never a key, a correct value or a command", () => {
  for (const language of ["ja", "en"]) {
    for (let index = 0; index <= lastHintStage; index++) {
      const texts = Object.values(hintStage(index, language));
      assert.equal(texts.length, 5);
      assert.doesNotMatch(texts.join("\n"), /SIMK|4\s?(℃|°C)|fridge cool|fridge reopen|query =|tc-keep/);
    }
  }
});

test("a stage is reached by what was read or saved, not by the score", () => {
  assert.equal(reachedHintStage({}), 0);
  assert.equal(reachedHintStage({ cooled: true }), 1);
  assert.equal(reachedHintStage({ logsRead: true }), 1);
  assert.equal(reachedHintStage({ trailRead: true }), 2);
  assert.equal(reachedHintStage({ contained: true }), 3);
});

test("the banner claims cooling only from the setting that was read back", () => {
  assert.equal(practiceIncident({ phase: "running", target: 70 }, true), "practice-hot");
  assert.equal(practiceIncident({ phase: "running", target: 4 }, false), "practice-cooled");
  assert.equal(practiceIncident({ phase: "running", target: 4 }, true), "practice-aws");
  assert.equal(practiceIncident({ phase: "win", target: 4 }, true), null);
});

test("each recovery item keeps done, not done and unverified apart without naming a fix", () => {
  const states = (report) => report.groups.flatMap(({ rows }) => rows.map(({ state }) => state));
  const partial = recoveryReport(verdict({ storage: true, permissions: null, kitchen: true }, { inventory: true, telemetry: false }, 4), true, "ja");
  assert.deepEqual(states(partial), ["done", "unknown", "open", "done", "open"]);
  const unread = recoveryReport(verdict(
    { app: null, storage: null, permissions: null, kitchen: null, service: null },
    { telemetry: null, inventory: null, open: null }, null), true, "ja");
  assert.deepEqual(states(unread), Array(5).fill("unknown"));
  assert.match(unread.title, /判定できません/);
  for (const language of ["ja", "en"]) {
    const text = JSON.stringify(recoveryReport(verdict({}), true, language));
    assert.doesNotMatch(text, /SIMK|fridge |Block Public Access|query|してください|Deactivate|Turn on/);
  }
});

test("without hints the verdict is only not cleared or could not be judged", () => {
  assert.deepEqual(recoveryReport(verdict({ storage: true }), false, "ja"), { title: "まだクリアしていません。", groups: [] });
  const unknown = verdict({ app: true, storage: null, permissions: true, kitchen: true, service: null },
    { inventory: true, open: true }, 4);
  assert.match(recoveryReport(unknown, false, "en").title, /could not be judged/);
  assert.match(recoveryReport(verdict({ app: true, storage: true, permissions: true, kitchen: true, service: true },
    { inventory: true, open: true }, 4), false, "ja").title, /復旧を確認しました/);
});

test("the timeline uses recorded events and the final state, not the click", () => {
  const actions = [
    mine(10, "PutParameter", setpointName),
    mine(20, "PutBucketPublicAccessBlock", "bucket", { PublicAccessBlockConfiguration: closed }),
    mine(30, "UpdateAccessKey", operations, { accessKeyId: otherKey, status: "Inactive" }),
    mine(40, "UpdateFunctionCode20150331v2", "controller"),
  ];
  const rows = practiceTimeline(evidence({}, actions), null, "ja");
  assert.deepEqual(rows.map(({ label }) => label),
    ["AWS側の原因", "AWS側の原因", "最初の温度異常", ...Array(4).fill("行った操作")]);
  assert.match(rows[2].text, /同じ時刻に同じキー/);
  assert.match(rows[3].text, /終了時の設定は70℃/);
  assert.match(rows[4].text, /無効の項目が残っていた/);
  assert.match(rows[5].text, /別のキー/);
  assert.match(rows[6].text, /確認していない/);
  assert.doesNotMatch(JSON.stringify(rows), /SIMK/);
  const done = practiceTimeline(evidence({
    setpoint: "4", publicAccessBlock: closed, accessKeys: [{ id: incidentKey, status: "Inactive" }],
  }, [...actions.toSpliced(2, 1), mine(35, "UpdateAccessKey", operations, { accessKeyId: incidentKey, status: "Inactive" })]),
  { revision: "r1", app: true }, "en");
  assert.match(done[4].text, /all four blocking settings were on/);
  assert.match(done[5].text, /exposed key was inactive/);
  assert.match(done[6].text, /works as specified/);
  assert.equal(practiceTimeline(evidence({ trail: null }), null, "ja"), null);
  assert.equal(practiceTimeline(null, null, "ja"), null);
});

test("the 64-bit edition's two identities are the player, and a refused call is no action", () => {
  const by = (user, seconds, name, resource, request, errorCode) => {
    const made = event(seconds, name, user, "TCSIM", resource, request);
    return errorCode ? { ...made, CloudTrailEvent: JSON.stringify({ requestParameters: request, errorCode }) } : made;
  };
  const rows = practiceTimeline(evidence({ setpoint: "4" }, [
    by("fridge-participant", 10, "PutBucketPublicAccessBlock", "bucket", { PublicAccessBlockConfiguration: closed }),
    by("fridge-repair", 20, "PutParameter", setpointName, {}),
    by("fridge-repair", 25, "UpdateFunctionCode20150331v2", "controller", {}, "InvalidParameterValueException"),
    by("fridge-repair", 30, "DeleteBucketPublicAccessBlock", "bucket", {}),
    by("fridge-repair", 40, "PutBucketPublicAccessBlock", "bucket", { PublicAccessBlockConfiguration: opened }),
  ]), null, "ja");
  // Loosening the bucket again is the player's own action, not a cause of the incident.
  assert.deepEqual(rows.map(({ label }) => label),
    ["AWS側の原因", "AWS側の原因", "最初の温度異常", "行った操作", "行った操作"]);
  assert.match(rows[3].text, /終了時の設定は4℃/);
  assert.match(rows[4].text, /S3の公開設定を保存した/);
});

test("an object read is never confirmed, and missing records are not proof of anything", () => {
  const memo = { bucketExposed: "suspected", keyUsed: "confirmed", objectRead: "confirmed" };
  const confirmed = (copy) => practiceClaims(copy, memo, "ja").map((claim) => claim.confirmed);
  assert.deepEqual(confirmed(evidence()), [true, true, false]);
  assert.deepEqual(confirmed(evidence({ reportedKeyId: null })), [true, false, false]);
  assert.deepEqual(confirmed(evidence({ trail: null })), [false, false, false]);
  assert.match(practiceClaims(null, memo, "ja")[0].text, /読み取れなかった/);
});

function mounted(readEvidence) {
  const page = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const { window } = new JSDOM(page);
  // jsdom has no modal dialogs. Only open and close matter here.
  window.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  window.HTMLDialogElement.prototype.close = function () { this.open = false; };
  const { document } = window;
  const play = mountPracticePlay(document, { language: "ja", elapsed: () => "0:10", session: () => ({ readEvidence }) });
  const q = (id) => document.getElementById(id);
  return { document, play, q };
}

test("guidance opens once per stage, waits while typing and never appears without hints", () => {
  const { document, play, q } = mounted();
  play.begin(true, "4.7");
  assert.equal(play.paused(), true);
  assert.equal(q("hackAlertGuide").hidden, false);
  q("hackAlert").close();
  play.offerHint();
  assert.equal(q("practiceHint").open, false, "The first guidance was already shown with the notice");
  play.observe("trail-read");
  const input = q("caseMemo").querySelector("input");
  q("caseMemo").open = true;
  input.focus();
  play.offerHint();
  assert.equal(q("practiceHint").open, false);
  input.blur();
  play.offerHint();
  assert.equal(q("practiceHint").open, true);
  assert.match(q("practiceHintTitle").textContent, /封じ込め/);
  q("practiceHint").close();
  play.offerHint();
  assert.equal(q("practiceHint").open, false, "Each guidance opens by itself only once");
  q("openPracticeHint").click();
  assert.equal(q("practiceHint").open, true);
  assert.equal(document.activeElement, document.body);

  play.reset();
  play.begin(false, "4.7");
  assert.equal(q("hackAlertGuide").hidden, true);
  assert.equal(q("openPracticeHint").hidden, true);
  q("hackAlert").close();
  play.observe("trail-read");
  play.offerHint();
  assert.equal(q("practiceHint").open, false);
  assert.equal(play.report(verdict({})), "まだクリアしていません。");
  assert.equal(q("practiceRecoveryRows").hidden, true);
});

test("the recovery guidance waits for the saved containment, not for a click", async () => {
  let copy = evidence({ publicAccessBlock: closed, accessKeys: [{ id: incidentKey, status: "Active" }, { id: otherKey, status: "Inactive" }] });
  let reads = 0;
  const { play, q } = mounted(async () => { reads += 1; return copy; });
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  play.begin(true, "4.7");
  q("hackAlert").close();
  play.observe("key-saved");
  await settle();
  play.offerHint();
  assert.equal(q("practiceHint").open, false, "Another key does not contain the incident");
  copy = evidence({ publicAccessBlock: closed, accessKeys: [{ id: incidentKey, status: "Inactive" }] });
  play.observe("key-saved");
  await settle();
  play.offerHint();
  assert.equal(q("practiceHint").open, true);
  assert.match(q("practiceHintTitle").textContent, /^復旧/);
  play.reset();
  play.begin(false, "4.7");
  play.observe("key-saved");
  await settle();
  assert.equal(reads, 2, "Without hints there is nothing to check for");
});

test("a retry keeps no notes, copies, results or debrief, and a late read cannot bring them back", async () => {
  const waiting = [];
  const reply = (copy) => { for (const resolve of waiting.splice(0)) resolve(copy); };
  const { play, q } = mounted(() => new Promise((resolve) => { waiting.push(resolve); }));
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  play.begin(true, "4.7");
  const [time] = q("caseMemo").querySelectorAll("input");
  const read = [...q("caseMemo").querySelectorAll("select")].at(-1);
  time.value = "03:58";
  read.value = "confirmed";
  q("saveEvidence").click();
  reply(evidence());
  await settle();
  assert.equal(q("caseMemo").querySelectorAll(".case-snapshot").length, 1);
  play.report(verdict({}));
  const finished = play.finish();
  reply(evidence());
  await finished;
  assert.match(q("practiceDebrief").textContent, /裏付ける記録は無い/);
  const late = play.finish();
  q("saveEvidence").click();
  play.reset();
  reply(evidence());
  await late;
  await settle();
  assert.equal(q("practiceDebrief").textContent, "");
  assert.equal(q("practiceRecoveryRows").textContent, "");
  assert.equal(q("caseMemo").querySelectorAll(".case-snapshot").length, 0);
  assert.equal(time.value, "");
  assert.equal(read.value, "unconfirmed");
  assert.equal(q("practiceDesk").hidden, true);
});

test("an unreadable copy says so instead of showing an empty record", async () => {
  const { play, q } = mounted(async () => evidence({ trail: null, accessKeys: null, revision: null }));
  play.begin(false, "4.7");
  q("saveEvidence").click();
  await new Promise((resolve) => setImmediate(resolve));
  const copy = q("caseMemo").querySelector(".case-snapshot").textContent;
  assert.equal(copy.match(/読み取れなかった/g).length, 3);
  assert.match(copy, /CloudTrail）読み取れなかった/);
  await play.finish();
  assert.match(q("practiceDebrief").textContent, /時系列を作れなかった/);

  const gone = mounted(async () => evidence({
    revision: null, setpoint: null, mode: null, publicAccessBlock: null, accessKeys: null, app: null, changes: null, trail: null,
  }));
  gone.play.begin(false, "4.7");
  gone.q("saveEvidence").click();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(gone.q("caseMemo").querySelector(".case-snapshot"), null);
  assert.match(gone.q("caseMemo").textContent, /控えは残していない/);
});
