import { beginnerStep } from "./beginner-guide.js";
import { runsPractice } from "./browser-support.js";
import { COLD, fresh, inspect, latestWrite, TICK_MS } from "./engine.js";
import { mountHeatMap } from "./heat-map.js";
import { teamMessages } from "./incident-feed.js";
import { kitchenHud, lunchLoss } from "./kitchen.js";
import {
  acceptsInGame,
  completions,
  inquiry,
  investigationRecords,
  investigationTimeline,
  matchesInvestigatedKey,
  mayAct,
  newLab,
  preserveInvestigation,
} from "./lab-workflow.js";
import { applyGameLanguage, foodLabel, say } from "./language.js";
import { byTime, logEntries, operationEntries } from "./log-entries.js";
import { nextHint } from "./next-hint.js";
import { connectionReadout, resultShareUrl, roundSummary, secondsRemaining } from "./outcome.js";
import { showPetals } from "./petals.js";
import { nextSurface } from "./play-cue.js";
import { advanceGame, patchedSource, sourceMode, starterSource } from "./player.js";
import * as practiceConfig from "./practice-config.js";
import { practiceGuide } from "./practice-guide.js";
import { mountPracticePlay } from "./practice-play.js";
import { showPracticeStartup } from "./practice-startup.js";
import { setpointRows } from "./setpoint-history.js";
import { mountTerminalDock } from "./terminal-dock.js";
import { mountToolOverlay } from "./tool-overlay.js";
import { mountTooltips } from "./tooltip.js";
import { applyIncidentPause, practiceIncident, visibleIncident } from "./visible-incident.js";
import { mountWorld } from "./world.js";

const language = applyGameLanguage(document, location.href);
const originalSource = starterSource(language);
const q = (id) => document.getElementById(id);
const start = q("start"),
  terminal = q("termPanel"),
  result = q("roundResult");
const { practiceHref } = practiceConfig;
const practiceMode =
  practiceHref !== null && new URL(location.href).searchParams.get("mode") === "practice";
const practiceRuns = runsPractice(practiceConfig.practiceEntry);
let practiceSession,
  practicePlay,
  practiceStop,
  practiceWork,
  practiceTimer,
  cloudVisited = false;
if (!practiceMode) {
  document.body.dataset.playMode = "beginner";
  q("cloudFile").after(q("sourceWorkspace"));
  terminal.querySelector("h2").textContent = say(
    "温度が変わった記録",
    "Temperature change history",
  );
  terminal.querySelector('[data-read-log="cat logs/app.log"]').textContent = say(
    "アプリの履歴を見る",
    "View app history",
  );
  terminal.querySelector('[data-read-log="cat logs/aws-changes.log"]').textContent = say(
    "AWSの履歴を見る",
    "View AWS history",
  );
} else {
  document.body.dataset.playMode = "practice";
  q("logsTab").hidden = true;
  terminal.setAttribute("role", "region");
  terminal.setAttribute("aria-labelledby", "terminalTitle");
  q("closeTerminalDock").hidden = false;
  q("awsTab").dataset.tip = say(
    "演習用AWSコンソールを開きます。",
    "Open the simulated AWS console.",
  );
  // The note explains both choices. A tip on the focused one would cover the other.
  for (const id of ["startStory", "startWithoutHints"]) delete q(id).dataset.tip;
  q("practiceChoiceNote").hidden = false;
  q("practiceChoiceNote").textContent = practiceRuns
    ? say(
        "ヒントありは、調査の区切りごとに、見る画面と確認することを短く案内する。ヒントなしは案内を出さない。事件・証跡・復旧の条件・得点は同じ。",
        "With hints, each stage briefly tells you where to look and what to check. Without hints, there is no guidance. The incident, evidence, recovery conditions and score are the same.",
      )
    : say(
        "上級編は、ブラウザの中で64ビットのLinuxを動かします。お使いのブラウザは、必要な機能（JSPI）に対応していません。Chrome・Edgeは137以降、Firefoxは153以降、Safariは27以降で開いてください。初級編は、このブラウザでも遊べます。",
        "The advanced edition runs 64-bit Linux inside your browser. This browser does not have a feature it needs (JSPI). Open this page in Chrome or Edge 137, Firefox 153, or Safari 27, or a later version. You can still play the beginner edition in this browser.",
      );
  q("practiceSources").hidden = false;
  q("practiceSources").href = practiceConfig.practiceEntry ? "./sources/arm64/" : "./sources/";
  q("practiceSources").textContent = say("ライセンスと対応ソース", "Licenses and source code");
  practicePlay = mountPracticePlay(document, {
    language,
    elapsed: () => clock(Math.floor((state.t * TICK_MS) / 1000)),
    session: () => practiceSession,
  });
  offerPracticeStart();
}
q("openingRoute").hidden = practiceMode;
if (!practiceMode) {
  q("openingRouteTitle").textContent = say(
    "店の冷蔵庫はネットにつながっている",
    "The kitchen fridge is connected to the internet",
  );
  q("openingRouteApp").textContent = say(
    "📱 店員が管理アプリで設定温度を変える",
    "📱 Staff choose a temperature in the management app",
  );
  q("openingRouteCloud").textContent = say(
    "☁️ AWSがその指示を冷蔵庫に届ける",
    "☁️ AWS sends the setting to the fridge",
  );
  q("openingRouteFridge").textContent = say(
    "🧊 冷蔵庫が設定に合わせて冷やす",
    "🧊 The kitchen fridge cools to the chosen setting",
  );
  q("openingRouteGoal").textContent = say(
    "まず冷やし、次に設定がまた変えられないようにする。",
    "Cool it first, then stop the setting from being changed again.",
  );
}
q("hackAlert").addEventListener("close", () => {
  if (state.beginnerNotice) send("dismiss-incident");
});
const surfaceTabs = [...q("surfaceTabs").querySelectorAll('[role="tab"]:not([hidden])')];
const terminalDock = practiceMode
  ? mountTerminalDock({
      panel: terminal,
      trigger: q("terminalDockTrigger"),
      dismiss: q("closeTerminalDock"),
      focusTerminal: () => practiceSession?.focusTerminal(),
    })
  : null;
const toolOverlay = practiceMode ? mountToolOverlay(q("toolOverlay")) : null;
if (toolOverlay) {
  toolOverlay.bind(q("expandTerminal"), terminal, "terminal", say("ターミナル", "Terminal"));
  toolOverlay.bind(q("expandConsole"), q("cloudPanel"), "console", "AWS");
}

function selectSurface(name, focus = false) {
  toolOverlay?.close();
  for (const tab of surfaceTabs) {
    const selected = tab.dataset.surface === name;
    tab.setAttribute("aria-selected", String(selected));
    tab.tabIndex = selected ? 0 : -1;
    q(tab.getAttribute("aria-controls")).hidden = !selected;
    if (selected && focus) tab.focus({ preventScroll: true });
  }
  if (name === "aws") {
    cloudVisited = true;
    if (practiceMode) practiceSession?.openConsole();
  }
  if (practiceMode && name === "fridge" && !practiceWork) void syncPracticeSetpoint();
  if (practiceMode) renderPracticeGuide();
  else renderGuide();
}
for (const tab of surfaceTabs) {
  tab.addEventListener("click", () => selectSurface(tab.dataset.surface));
  tab.addEventListener("keydown", (event) => {
    const visibleTabs = surfaceTabs.filter((candidate) => candidate.getClientRects().length > 0);
    const active = visibleTabs.indexOf(tab);
    const last = visibleTabs.length - 1;
    const next = {
      ArrowRight: active === last ? 0 : active + 1,
      ArrowLeft: active === 0 ? last : active - 1,
      Home: 0,
      End: last,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    selectSurface(visibleTabs[next].dataset.surface, true);
  });
}
const buttons = [...document.querySelectorAll("[data-act]")];
const draw = mountHeatMap(q("heatMap"));
const yen = (n) => "¥" + n.toLocaleString("ja-JP");
const clock = (n) =>
  `${String(Math.floor(n / 60)).padStart(2, "0")}:${String(n % 60).padStart(2, "0")}`;
let state = fresh(),
  lab = newLab(),
  myOperations = [],
  send,
  backup;
const playing = () => state.phase === "running";
function tag(id, text, tone = "") {
  const n = q(id);
  if (n.textContent !== String(text)) n.textContent = text;
  n.dataset.tone = tone;
}
// One consequence, next to the control that caused it. Never lock play behind the explanation.
const ALERT_SHAKE_MS = 450;
const ALERT_SHAKE_FRAMES = [0, -6, 6, -6, 6, 0].map((px) => ({ transform: `translateX(${px}px)` }));
function replayAlert(notice) {
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches)
    notice.animate(ALERT_SHAKE_FRAMES, { duration: ALERT_SHAKE_MS, easing: "ease-in-out" });
  notice.scrollIntoView({ block: "nearest", behavior: "smooth" });
}
function actionFeedback(id, message, tone = "good") {
  if (practiceMode) return;
  const notice = q(id);
  tag(id, message, tone);
  notice.hidden = !message;
}
function print(text, tone = "") {
  const out = q("output"),
    row = document.createElement("div");
  row.textContent = text;
  row.dataset.tone = tone;
  out.append(row);
  if (out.children.length > 85) out.firstElementChild.remove();
  out.scrollTop = out.scrollHeight;
  return row;
}
function actionDisabled(action) {
  if (!playing() || !mayAct(lab, action)) return true;
  if (action === "bucket-private" && !state.exposedKeyDisabled) return true;
  if (action === "ops-fix" && !q("iamKey").value) return true;
  const applied = {
    "app-fix": state.appPolicy === "restricted",
    "ops-fix": state.exposedKeyDisabled,
    "bucket-private": state.bucketPrivate,
    "local-cool": state.target === 4,
    check: state.verified,
  };
  return applied[action] === true;
}
function controls() {
  if (practiceMode) {
    q("sendCold").hidden = true;
    renderPracticeGuide();
    return;
  }
  q("cloudControls").hidden = false;
  renderLogin();
  q("cloudFile").hidden = false;
  q("cloudFile").disabled =
    !playing() ||
    !lab.login ||
    !lab.app ||
    (state.appPolicy === "restricted" && !state.lambdaDrift);
  tag(
    "labSession",
    lab.login ? say("模擬セッション", "Simulated session") : say("未ログイン", "Signed out"),
    lab.login ? "good" : "",
  );
  renderCue();
  tag(
    "investigationStatus",
    lab.app || lab.ops
      ? `${say("調査済み：", "Reviewed: ")}${[lab.app ? say("管理アプリ", "App") : "", lab.ops ? say("運用変更", "AWS changes") : ""].filter(Boolean).join(say("／", " / "))}`
      : say(
          "権限を変更する前に、ターミナルで履歴を調査してください。",
          "Check the logs before changing cloud settings.",
        ),
  );
  renderActionButtons();
  renderContainment();
  renderGuide();
}
function renderContainment() {
  const iamVisible = lab.login && lab.preserved;
  q("iamPanel").hidden = !iamVisible;
  tag("iamHeading", say("IAM：アクセスキー", "IAM: access keys"));
  tag("iamKeyLabel", say("無効化するアクセスキー", "Access key to deactivate"));
  tag("iamKeyPrompt", say("アクセスキーを選ぶ", "Select an access key"));
  tag(
    "iamStatus",
    state.exposedKeyDisabled
      ? say(`${lab.evidenceKey} は無効です。`, `${lab.evidenceKey} is inactive.`)
      : say(
          "保存したイベントのキーIDを確認して、対象だけを無効にします。",
          "Use the key ID in the saved event to deactivate only the affected key.",
        ),
  );
  q("iamKey").disabled = !iamVisible || !playing() || state.exposedKeyDisabled;
  q("s3Evidence").hidden = !iamVisible || !state.exposedKeyDisabled;
  if (!q("s3Evidence").hidden) {
    tag(
      "s3Evidence",
      say(
        `S3の調査結果：公開されていたバックアップに ${lab.evidenceKey} がありました。誰がファイルを読んだかは不明です。`,
        `S3 finding: a publicly accessible backup contained ${lab.evidenceKey}. The record does not show who read the file.`,
      ),
    );
  }
}
function renderPracticeGuide() {
  const guide = practicePlay.hints ? practiceGuide(state, language) : null;
  const terminalButton = q("practiceOpenTerminal");
  terminalButton.hidden = !guide?.showTerminal || q("kitchenHud").hidden;
  q("nextHint").hidden = !guide;
  tag("nextHintText", guide?.text ?? "");
  tag("nextHintWhy", "");
}
function renderLogin() {
  const login = q("labLogin");
  login.disabled = !playing() || lab.login;
  login.textContent = lab.login ? say("ログイン済み", "Signed in") : say("ログイン", "Sign in");
  login.setAttribute(
    "aria-label",
    lab.login
      ? say("演習アカウントにログイン済み", "Signed in to the exercise account")
      : say("演習アカウントでログイン", "Sign in to the exercise account"),
  );
}
function renderActionButtons() {
  for (const b of buttons) {
    b.hidden = false;
    b.disabled = actionDisabled(b.dataset.act);
  }
}
function renderCue() {
  const cue = nextSurface(state, lab);
  const canCool = playing() && state.target !== 4;
  q("sendCold").hidden = !playing();
  q("sendCold").disabled = !canCool;
  const write = latestWrite(state);
  q("mapThreat").hidden =
    !playing() ||
    !write ||
    write.blocked ||
    (state.appPolicy === "restricted" && write.stage === "ingress");
  q("mapThreat").dataset.cue = String(cue === "terminal");
}
function guideStep() {
  return beginnerStep(state, lab, {
    consoleOpen: cloudVisited,
    editorOpen: !q("sourceWorkspace").hidden,
    sourceReady: sourceMode(q("sourceEditor").value) === "bound-parameters",
  });
}
let highlightedControl;
let investigationRound = -1;
function nextGuideControl(selector) {
  if (selector === "#mapCloud") return q("awsTab");
  if (selector === "#editApp") selector = "#cloudFile";
  const control = document.querySelector(selector);
  const panel = control?.closest('[role="tabpanel"]');
  if (!panel?.hidden) return control;
  return surfaceTabs.find((tab) => tab.getAttribute("aria-controls") === panel.id);
}
const clockAt = (tick) => clock(Math.floor((tick * TICK_MS) / 1000));
const incidentTick = () => state.checkpoints.find((entry) => entry.stage === "automation")?.t ?? 0;
function renderSetpointHistory() {
  const rows = setpointRows(state.setpoints, clockAt, language).map((row) => {
    const item = document.createElement("li");
    item.dataset.actor = row.unsafe ? "unknown" : "known";
    const time = document.createElement("time");
    time.textContent = row.time;
    const actor = document.createElement("span");
    actor.textContent = row.actor;
    const change = document.createElement("strong");
    change.textContent = `${row.from} → ${row.to}`;
    item.append(time, actor, change);
    return item;
  });
  q("setpointHistory").replaceChildren(...rows);
}
function renderIncidentRecord() {
  const record = q("incidentRecord");
  record.hidden = practiceMode || !playing();
  if (record.hidden) {
    delete record.dataset.incident;
    return;
  }
  const incidentKey = `${state.setpoints.length}:${state.checkpoints.length}:${myOperations.length}`;
  if (record.dataset.incident === incidentKey) return;
  record.dataset.incident = incidentKey;
  renderSetpointHistory();
  const selected = terminal.querySelector('[data-read-log][aria-pressed="true"]');
  if (selected && selected.dataset.readLog !== "logs")
    renderLogFeedback(selected.dataset.readLog === "cat logs/app.log");
}
function recordOperation(action) {
  myOperations = [...myOperations, { t: state.t, action, seenSetpoints: state.setpoints.length }];
}
function renderNextHint(step) {
  q("nextHint").hidden = practiceMode || !playing();
  const hint = nextHint(step, state, language);
  tag("nextHintText", hint.text);
  tag("nextHintWhy", hint.why);
}
function renderGuide() {
  const step = practiceMode ? null : guideStep();
  const firstCooling = step?.[0] === "#sendCold" && !state.localReset;
  const firstInvestigation = Boolean(step) && !firstCooling && !lab.app;
  const beforeRecurrence =
    !practiceMode &&
    state.phase === "running" &&
    !state.checkpoints.some((entry) => entry.stage === "automation");
  const arena = q("arena");
  arena.toggleAttribute("data-first-cooling", firstCooling);
  arena.toggleAttribute("data-first-investigation", firstInvestigation);
  arena.toggleAttribute("data-before-recurrence", beforeRecurrence);
  const selector = step?.[0];
  const target = selector ? nextGuideControl(selector) : null;
  renderIncidentRecord();
  renderNextHint(step);
  const editOpen = !q("sourceWorkspace").hidden;
  renderSourceToggle(editOpen);
  q("lambdaDriftNote").hidden = practiceMode || !state.lambdaDrift;
  const sourceFixed = sourceMode(q("sourceEditor").value) === "bound-parameters";
  q("chooseBound").disabled = !practiceMode && sourceFixed;
  q("deployFile").disabled = !practiceMode && editOpen && !sourceFixed;
  if (highlightedControl === target) return;
  highlightedControl?.removeAttribute("data-guide-target");
  target?.setAttribute("data-guide-target", "");
  highlightedControl = target;
}
function openPanel(which) {
  selectSurface(which === "cloud" ? "aws" : "fridge");
}
function renderKitchen(s) {
  const hud = kitchenHud(s),
    board = q("foodBoard"),
    meter = q("walletMeter");
  for (const food of hud.rows) {
    let row = board.querySelector('[data-food="' + food.id + '"]');
    if (!row) {
      row = document.createElement("div");
      row.className = "hud-food-row";
      row.dataset.food = food.id;
      row.setAttribute("role", "img");
      food.slots.forEach(() => {
        const slot = document.createElement("span");
        slot.className = "hud-food";
        slot.setAttribute("aria-hidden", "true");
        const icon = document.createElement("span");
        icon.textContent = food.icon;
        slot.append(icon);
        row.append(slot);
      });
      board.append(row);
    }
    row.setAttribute("aria-label", foodLabel(food, language));
    [...row.children].forEach((slot, i) => {
      if (slot.dataset.state !== food.slots[i]) slot.dataset.state = food.slots[i];
      slot.dataset.hot = String(food.warming && food.slots[i] === "stock");
      slot.style.setProperty("--heat", Math.min(1, food.stress / food.ticks));
    });
  }
  if (!meter.children.length)
    hud.wallet.forEach(() => {
      const segment = document.createElement("i");
      segment.setAttribute("aria-hidden", "true");
      meter.append(segment);
    });
  [...meter.children].forEach((el, i) => {
    el.style.setProperty("--fund", Math.round(hud.wallet[i] * 100) + "%");
  });
  meter.setAttribute("aria-valuemax", hud.maxLoss);
  meter.setAttribute("aria-valuenow", Math.max(0, hud.maxLoss - hud.total));
  tag("cashLoss", "−" + yen(hud.total), hud.total ? "bad" : "");
  q("cashLoss").setAttribute(
    "aria-label",
    say(`損失 ${hud.total.toLocaleString("ja-JP")}円`, `Loss: ${yen(hud.total)}`),
  );
  q("impactIcons").hidden = !(hud.missed || hud.mentions || hud.supplier);
  q("orderNote").hidden = !hud.missed;
  q("orderNote").setAttribute(
    "aria-label",
    say(`注文を${hud.missed}食取り消し`, `${hud.missed} orders cancelled`),
  );
  tag("orderCount", hud.missed);
  q("supplierNote").hidden = !hud.supplier;
  q("serviceFeed").hidden = !hud.mentions;
  q("serviceFeed").setAttribute(
    "aria-label",
    say(`営業への影響 ${hud.mentions}件`, `${hud.mentions} reports of impact`),
  );
  tag("serviceFeedCount", hud.mentions);
}
function renderTeamChat(s) {
  const panel = q("teamChat"),
    list = q("teamChatMessages"),
    rows = teamMessages(s, language);
  panel.hidden = !rows.length;
  q("chatHistory").hidden = rows.length < 2;
  const key = rows.map((x) => x.key).join(",");
  if (list.dataset.rows === key) return;
  list.dataset.rows = key;
  list.replaceChildren(
    ...rows.map((x, i) => {
      const row = document.createElement("li"),
        avatar = document.createElement("span"),
        text = document.createElement("p");
      avatar.className = "chat-avatar";
      avatar.setAttribute("aria-hidden", "true");
      avatar.textContent = x.icon;
      text.textContent = x.text;
      const author = document.createElement("strong");
      author.textContent = x.name;
      const body = document.createElement("div");
      body.append(author, text);
      row.append(avatar, body);
      if (x.event) {
        const link = document.createElement("button");
        link.type = "button";
        link.textContent = say("ログ", "Logs");
        link.setAttribute(
          "aria-label",
          say(`通信 ${x.event} のログを開く`, `Open log for ${x.event}`),
        );
        link.addEventListener("click", () => jumpToLogs(x.event));
        row.append(link);
      }
      if (i === rows.length - 1) row.classList.add("chat-latest");
      return row;
    }),
  );
  list.scrollTop = list.scrollHeight;
}
function stageLabel(s) {
  if (s.phase === "idle") return say("待機中", "Ready");
  if (s.checkpoints.some((x) => x.stage === "automation"))
    return say("第2ラウンド：AWSの権限", "Round 2: AWS access");
  return s.appPolicy === "restricted"
    ? say("Lambda更新済み", "Lambda updated")
    : say("第1ラウンド：管理アプリ", "Round 1: Management app");
}
function statusLabel(s) {
  if (s.phase === "idle") return say("待機中", "Ready");
  if (s.phase === "win") return say("営業続行", "Open for business");
  if (s.phase === "fail") return say("時間切れ", "Time is up");
  if (s.mode === "offline") return say("通信断", "Disconnected");
  return s.mode === "verified" ? say("現地操作", "Local control") : say("対応中", "In progress");
}
function renderWrite(s) {
  const write = latestWrite(s, language);
  q("mapWrite").hidden = !write;
  if (write) {
    tag("mapWriteSummary", write.command + "  ·  " + write.outcome);
    tag(
      "mapWriteDetail",
      write.id +
        " / " +
        write.time +
        " ｜ " +
        write.source +
        say("から冷蔵庫へ ｜ ", " → fridge | ") +
        write.command +
        " ｜ " +
        write.outcome,
    );
    q("mapWrite").dataset.tone = write.blocked ? "good" : "bad";
  }
}
function renderTemperature(previous, current) {
  const displayed = current.temp.toFixed(1);
  const delta = Number(displayed) - Number(previous.temp.toFixed(1));
  let direction = ["→", say("横ばい", "Steady"), ""];
  if (delta > 0) direction = ["↑", say("上昇中", "Rising"), "bad"];
  else if (delta < 0) direction = ["↓", say("下降中", "Falling"), "good"];
  const tone = current.temp > COLD ? "bad" : "good";
  tag("localTemperature", `${displayed}℃`, tone);
  tag("temperatureTrend", direction[0], direction[2]);
  q("temperatureTrend").setAttribute("aria-label", direction[1]);
  tag("terminalDegrees", `🌡 ${displayed}℃`, tone);
}
function recoveryFeedbackEnglish(s, ok) {
  if (ok) return "Recovery verified.";
  if (!s.checkpoints.some((entry) => entry.stage === "automation"))
    return "Not recovered yet. Follow the next step.";
  if (!s.exposedKeyDisabled) return "Not recovered yet. Deactivate the exposed IAM access key.";
  if (!s.bucketPrivate) return "Not recovered yet. Make the S3 bucket private.";
  if (s.lambdaDrift) return "Not recovered yet. Deploy the fixed Lambda version again.";
  if (s.target !== 4) return "Not recovered yet. Set the refrigerator to 4°C.";
  return "Not recovered yet. Check that the kitchen is receiving temperature readings.";
}
function renderCheckFeedback(previous, current) {
  if (!current || current.count <= (previous?.count ?? 0)) return;
  const japanese = current.ok
    ? `本復旧を完了した。${current.reason}`
    : `まだ終わっていません。${current.reason}`;
  const message = language === "en" ? recoveryFeedbackEnglish(state, current.ok) : japanese;
  actionFeedback("cloudFeedback", message, current.ok ? "good" : "bad");
  replayAlert(q("cloudFeedback"));
}
function renderActionFeedback(was, s) {
  if (was.phase !== "running" || s.phase !== "running") return;
  const recurring =
    !was.checkpoints.some((entry) => entry.stage === "automation") &&
    s.checkpoints.some((entry) => entry.stage === "automation");
  if (recurring) actionFeedback("cloudFeedback", "");
  renderCheckFeedback(was.checkResult, s.checkResult);
  if (!was.bucketPrivate && s.bucketPrivate)
    actionFeedback(
      "cloudFeedback",
      say(
        "S3は外から見えなくなった。すでに持ち出された鍵はまだ使える。",
        "S3 is no longer public. The exposed key still works until it is deactivated.",
      ),
    );
  if (!was.exposedKeyDisabled && s.exposedKeyDisabled)
    actionFeedback(
      "cloudFeedback",
      say(
        "流出した鍵はもう使えない。動いているLambdaはまだ修正前の版。",
        "The exposed key no longer works. The old Lambda version still needs to be replaced.",
      ),
    );
}
const incidentCopy = {
  app: [
    "HACKED｜管理アプリから侵入",
    "管理アプリ経由の指示で、冷蔵庫の設定が4℃から70℃に。まず本体を冷やす。",
    "HACKED | Management app",
    "A command through the app changed the fridge setting from 4°C to 70°C. Cool the fridge first.",
  ],
  cooled: [
    "冷却を再開｜侵入口は残っている",
    "設定は4℃に戻った。温度が変わった記録から、どこを通った指示か調べる。",
    "Cooling again | The entry point is still open",
    "The setting is back at 4°C. Check the temperature change record to find where the command came from.",
  ],
  "app-fixed": [
    "管理アプリを修正",
    "アプリから同じ操作は通らなくなった。冷蔵庫を見守る。",
    "Management app fixed",
    "The same action no longer works through the app. Keep an eye on the fridge.",
  ],
  cloud: [
    "HACKED AGAIN｜今度はAWS側",
    "直したはずなのに、冷蔵庫の設定がまた70℃に。AWSの変更履歴で再発時刻を調べる。",
    "HACKED AGAIN | This time, AWS",
    "The fridge is set to 70°C again. Check the AWS change history for what happened at that time.",
  ],
  "bucket-closed": [
    "S3の公開を停止｜復旧は途中",
    "外からS3を読めなくした。AWS側の不正な変更を止め、実行版も確認する。",
    "S3 is no longer public | Recovery is not finished",
    "External reads to S3 are blocked. Stop unauthorized changes in AWS and check the running version.",
  ],
  blocked: [
    "再侵害をブロック",
    "AWS側からの不正な指示は冷蔵庫に反映されなかった。",
    "Second attempt blocked",
    "The unauthorized command from AWS did not reach the fridge.",
  ],
  "cloud-fixed": [
    "AWS側も修正｜最後に動作確認",
    "公開設定と実行版を直した。冷却と厨房からの監視が戻ったか確認する。",
    "AWS fixed | Verify recovery",
    "Public access and the running version are fixed. Verify cooling and the kitchen temperature feed.",
  ],
  "practice-hot": [
    "冷蔵庫の設定が70℃になっている",
    "庫内の温度が上がっている。厨房への温度通知も止まっている。",
    "The refrigerator is set to 70°C",
    "It is getting warmer inside, and the kitchen receives no temperature notices.",
  ],
  "practice-cooled": [
    "設定が4℃に戻った",
    "庫内を冷やしているが、原因はまだ残っている。",
    "The setting is back at 4°C",
    "It is cooling again, but the cause is still there.",
  ],
  "practice-aws": [
    "AWS側にも変更の記録がある",
    "冷蔵庫は冷えている途中。最初の温度異常とは別の出来事として残っている。",
    "Changes are also recorded on the AWS side",
    "The refrigerator is cooling. These are separate events from the first temperature anomaly.",
  ],
};
function renderVisibleIncident(s) {
  const panel = q("beginnerIncident");
  const scene = practiceMode
    ? practiceIncident(s, practicePlay.awsSeen)
    : visibleIncident(s, false);
  panel.hidden = scene === null;
  if (scene === null) {
    delete panel.dataset.scene;
    return;
  }
  if (panel.dataset.scene === scene) return;
  panel.dataset.scene = scene;
  const [title, detail, enTitle, enDetail] = incidentCopy[scene];
  tag("beginnerIncidentTitle", say(title, enTitle));
  tag("beginnerIncidentDetail", say(detail, enDetail));
  tag("incidentAppName", say("管理アプリ", "App"));
  tag("incidentFridgeName", say("冷蔵庫", "Fridge"));
}
function showHackAlert(was, current) {
  const note = current.beginnerNotice;
  if (
    practiceMode ||
    !note ||
    (was.beginnerNotice?.time === note.time && was.beginnerNotice.kind === note.kind)
  )
    return;
  const cloud = note.kind === "cloud";
  const dialog = q("hackAlert");
  dialog.dataset.kind = note.kind;
  tag(
    "hackAlertTitle",
    cloud
      ? say("HACKED AGAIN｜今度はAWS側", "HACKED AGAIN | This time, AWS")
      : say("HACKED｜管理アプリから侵入", "HACKED | Management app"),
  );
  tag(
    "hackAlertDetail",
    cloud
      ? say(
          "修正したはずなのに、冷蔵庫の設定がまた70℃に。再発した時刻のAWSの記録を見よう。",
          "The setting went back to 70°C after the fix. Open AWS history for the time it happened.",
        )
      : say(
          "在庫検索の入力に、温度設定を変える指示が混ざっていた。冷蔵庫の設定は勝手に4℃から70℃に。",
          "An inventory search contained an unexpected change to the temperature setting. The setting went from 4°C to 70°C.",
        ),
  );
  tag(
    "hackAlertRoute",
    cloud
      ? say(
          "調査の出発点：冷蔵庫の設定が変わった時刻",
          "Start with the time the fridge setting changed",
        )
      : say("管理アプリ → AWS → 冷蔵庫", "Management app → AWS → Fridge"),
  );
  tag("ackHackAlert", say("続ける", "Continue"));
  if (!dialog.open) dialog.showModal();
}
function renderIncidentBrief(incident) {
  // In practice the banner is itself a live region in both languages. The
  // engine's own titles are Japanese only and would be read out as a repeat.
  if (practiceMode) {
    tag("brief", "");
    return;
  }
  const opening = "ランチ前、冷蔵庫の温度が上がり始めた。食材を守り、営業を続けよう。";
  const message =
    incident.title === opening
      ? say(opening, "The refrigerator is warming up. Keep the food cold and the restaurant open.")
      : incident.title;
  tag("brief", message, incident.kind);
}
function renderFridgeCondition(s) {
  const temperatureCondition = s.temp > 8 ? "cooling" : "normal";
  q("fridgeReadout").dataset.fridgeCondition = s.target !== 4 ? "unsafe" : temperatureCondition;
}
function render(s) {
  const was = state;
  state = s;
  tag("stageTag", stageLabel(s));
  const idle = s.phase === "idle";
  q("reopenStory").hidden = !idle;
  if (!idle && q("openingStory").open) q("openingStory").close();
  q("matchMetrics").hidden = idle;
  q("operationsStatus").hidden = idle;
  q("playDeck").hidden = idle;
  // The guest runs until the next attempt, so its history stays readable after the result.
  terminalDock?.setAvailable(!idle);
  q("fridgeReadout").hidden = s.phase === "idle";
  if (was.phase !== "running" && s.phase === "running") showFridge();
  const x = connectionReadout(s);
  tag("fridgeSetPoint", x.setPoint, s.target !== 4 ? "bad" : "");
  q("fridgeReadout").toggleAttribute("data-burning", s.phase === "running" && s.target !== 4);
  renderFridgeCondition(s);
  renderTemperature(was, s);
  renderActionFeedback(was, s);
  tag("kitchenTemperature", x.kitchen, x.monitoring ? "good" : "bad");
  tag("kitchenEffect", x.sampleLabel, x.monitoring ? "good" : "bad");
  tag("timer", clock(secondsRemaining(s.t)));
  renderIncidentBrief(s.incident);
  renderVisibleIncident(s);
  renderWrite(s);
  const finished = s.phase === "win" || s.phase === "fail";
  const statusTone = s.phase === "win" ? "good" : "";
  tag("statusTag", statusLabel(s), s.mode === "offline" ? "bad" : statusTone);
  if (finished && was.phase === "running") showResult(s);
  controls();
  tag("mcuState", say(`設定 ${s.target}℃`, `Set to ${s.target}°C`));
  draw(s);
  renderKitchen(s);
  renderTeamChat(s);
  start.hidden = s.phase === "idle";
  start.textContent = playing() ? say("やり直す", "Restart") : say("再挑戦", "Try again");
  showHackAlert(was, s);
}
function localClock() {
  if (backup) return;
  send = (k) => {
    if (k === "dismiss-incident" || acceptsInGame(k)) {
      const next = applyIncidentPause(state, k, advanceGame);
      if (next !== state) render(next);
    }
  };
  backup = setInterval(() => send("tick"), TICK_MS);
}
try {
  const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  let waiting = false;
  send = (k) => {
    if (k === "start") waiting = true;
    worker.postMessage(k);
  };
  worker.onmessage = (e) => {
    waiting = false;
    render(e.data);
  };
  worker.onerror = () => {
    worker.terminate();
    localClock();
    if (waiting) send("start");
  };
} catch {
  localClock();
}
function launch() {
  if (practiceMode) {
    returnToPracticeStart();
    return;
  }
  q("teamChatMessages").dataset.expanded = "false";
  q("chatHistory").setAttribute("aria-expanded", "false");
  q("sourceEditor").value = originalSource;
  q("sourceWorkspace").hidden = true;
  for (const id of ["logFeedback", "cloudFeedback"]) actionFeedback(id, "");
  q("mapWrite").open = false;
  q("consoleInput").value = "";
  refreshCompletions();
  showCommand(false);
  for (const b of document.querySelectorAll("[data-read-log]"))
    b.setAttribute("aria-pressed", "false");
  lab = newLab();
  investigationRound += 1;
  q("awsEvidenceRows").replaceChildren();
  q("iamKey").value = "";
  q("awsEvidenceStatus").hidden = true;
  renderAwsEvidence(false);
  myOperations = [];
  q("output").replaceChildren();
  tag("investigationHint", say("❄ 冷蔵庫を4℃に戻す", "❄ Set the refrigerator to 4°C"));
  if (result.open) result.close();
  cloudVisited = false;
  selectSurface("fridge");
  controls();
  send("start");
}
start.addEventListener("click", launch);
q("startStory").addEventListener("click", () => {
  if (practiceMode) void launchPractice(true);
  else launch();
});
q("startWithoutHints").addEventListener("click", () => void launchPractice(false));
function openStory() {
  const story = q("openingStory");
  if (!story.open && state.phase === "idle") story.showModal();
}
q("reopenStory").addEventListener("click", openStory);
q("closeStory").textContent = say("閉じる", "Close");
q("closeStory").hidden = practiceMode;
q("closeStory").addEventListener("click", () => q("openingStory").close());
q("openingStory").addEventListener("close", () => {
  if (state.phase === "idle" && !q("openingStory").open) q("reopenStory").focus();
});
q("openingStory").addEventListener("cancel", (event) => {
  if (practiceMode && practiceWork) event.preventDefault();
});
q("playAgain").addEventListener("click", launch);
function updatePracticeSetpoint(snapshot) {
  if (snapshot.Setpoint !== "4" && snapshot.Setpoint !== "70") return;
  const target = Number(snapshot.Setpoint);
  if (target === 4) practicePlay.observe("cooled");
  if (target !== state.target) render({ ...state, target, appTarget: target });
}

let setpointInFlight = false;
async function syncPracticeSetpoint() {
  const session = practiceSession;
  if (!session || setpointInFlight || practiceWork || !playing()) return;
  setpointInFlight = true;
  try {
    const snapshot = await session.readSetpoint();
    if (session !== practiceSession || practiceWork || !playing()) return;
    updatePracticeSetpoint(snapshot);
  } catch (error) {
    if (session !== practiceSession) return;
    console.warn("Could not read the practice refrigerator setpoint", error);
    tag(
      "practiceEvidence",
      say("設定温度を読み取れませんでした。", "Could not read the device setpoint."),
    );
  } finally {
    setpointInFlight = false;
  }
}

function offerPracticeStart() {
  q("startStory").hidden = !practiceRuns;
  q("playBeginner").hidden = practiceRuns;
  q("playBeginner").href = `./?lang=${language}`;
  q("playBeginner").textContent = say("初級編で遊ぶ", "Play the beginner edition");
  q("startStory").disabled = false;
  q("startStory").textContent = say("ヒントありで始める", "Start with hints");
  q("startWithoutHints").hidden = !practiceRuns;
}

// Every attempt starts from the choice of mode. Nothing carries over: the guest,
// notices, guidance, memo and verdicts all belong to one attempt.
function returnToPracticeStart() {
  if (practiceWork) return;
  clearInterval(practiceTimer);
  practiceStop = practiceSession?.stop();
  // A failed stop is reported by the next start, which waits for it.
  practiceStop?.catch(() => undefined);
  practiceSession = undefined;
  if (result.open) result.close();
  resetTerminalPosition();
  practicePlay.reset();
  render(fresh());
  selectSurface("fridge");
  offerPracticeStart();
  openStory();
}

async function launchPractice(withHints) {
  if (practiceWork || !practiceRuns) return;
  practiceWork = true;
  const button = q("startStory");
  button.disabled = true;
  button.textContent = say("環境を立ち上げています…", "Starting the environment…");
  q("startWithoutHints").hidden = true;
  const startup = showPracticeStartup(document);
  startup.log(
    say("起動を開始", "Startup started"),
    say("演習環境を読み込んでいます", "Loading the exercise"),
  );
  try {
    const stopping = practiceStop;
    practiceStop = undefined;
    await stopping;
    const entry = practiceConfig.practiceEntry ?? "shared-practice.mjs";
    if (entry !== "shared-practice.mjs" && entry !== "arm64-practice.mjs") {
      throw new Error("Unsupported practice runtime entry");
    }
    const bundle = new URL(practiceHref, location.href);
    if (bundle.origin !== location.origin) throw new Error("Practice runtime must be same-origin");
    const path = new URL(entry, bundle);
    const runtime = await import(path.href);
    practiceSession = await runtime.startSharedPractice(
      document,
      async () => {
        if (practiceWork || state.phase !== "running") return;
        practiceWork = true;
        try {
          applyPracticeEvidence(await practiceSession.verify());
        } catch (error) {
          console.warn("Could not check the recovery", error);
          tag("practiceEvidence", practicePlay.unjudged());
        } finally {
          practiceWork = false;
        }
      },
      (message, waiting) => startup.log(message, waiting),
      (activity) => {
        practicePlay.observe(activity);
        if (playing()) renderVisibleIncident(state);
      },
    );
    if (result.open) result.close();
    render({ ...advanceGame(fresh(), "start"), practice: true, awaitingSample: true });
    const pulse = () => {
      // Reading a notice or a hint does not cost game time.
      if (practiceWork || state.phase !== "running" || practicePlay.paused()) return;
      render(advanceGame(state, "tick"));
      practicePlay.offerHint();
      // Console visibility must not control the fridge's telemetry clock.
      if (state.t % 3 === 0) void syncPracticeSetpoint();
    };
    practiceTimer = setInterval(() => void pulse(), TICK_MS);
    startup.finish(true);
    cloudVisited = false;
    selectSurface("fridge");
    q("fridgeTab").focus({ preventScroll: true });
    practicePlay.begin(withHints, state.temp.toFixed(1));
    controls();
  } catch (error) {
    console.warn("Could not start the practice environment", error);
    startup.log(
      say("環境を準備できませんでした", "Could not prepare the environment"),
      say("起動できませんでした", "Startup failed"),
    );
    startup.finish(false);
    offerPracticeStart();
  } finally {
    practiceWork = false;
  }
}
function applyPracticeEvidence(evidence) {
  const title = practicePlay.report(evidence);
  tag("practiceEvidence", title);
  const { app, storage, permissions, kitchen, service } = evidence.progress;
  const appPolicy = app ? "restricted" : "legacy";
  const opsPolicy = permissions ? "scoped" : "exception";
  const next = {
    ...state,
    target: evidence.target ?? state.target,
    appTarget: evidence.target ?? state.appTarget,
    appPolicy: app === null ? state.appPolicy : appPolicy,
    opsPolicy: permissions === null ? state.opsPolicy : opsPolicy,
    bucketPrivate: storage ?? state.bucketPrivate,
    awaitingSample: kitchen !== true,
    verified: service === true,
    practiceEvidenceChecked: true,
    practiceReadbacks: [app, storage, permissions, service],
    sample: kitchen === true ? { temp: evidence.sample, t: state.t } : state.sample,
    incident: { title, kind: service ? "good" : "info" },
  };
  if (service && next.stock >= 3) {
    next.phase = "win";
    clearInterval(practiceTimer);
  }
  render(next);
}
function showFridge() {
  selectSurface("fridge");
}
q("mapCloud").addEventListener("click", () => selectSurface("aws", true));
q("mapDevice").addEventListener("click", () => selectSurface("fridge", true));
q("sendCold").addEventListener("click", () => {
  if (!practiceMode && playing() && state.target !== 4) send("local-cool");
});
q("practiceOpenTerminal").addEventListener("click", () => {
  terminalDock?.show(true);
});
q("mapThreat").addEventListener("click", () => jumpToLogs(latestWrite(state)?.id));
q("chatHistory").addEventListener("click", () => {
  const list = q("teamChatMessages"),
    expanded = list.dataset.expanded !== "true";
  list.dataset.expanded = String(expanded);
  q("chatHistory").setAttribute("aria-expanded", String(expanded));
  if (expanded) list.scrollTop = 0;
});
q("labLogin").addEventListener("click", () => {
  if (!playing()) return;
  lab.login = true;
  recordOperation("login");
  controls();
  actionFeedback(
    "cloudFeedback",
    say(
      "演習用のAWSにログインした。ここから設定を直せる。",
      "Signed in to the AWS exercise. You can now make changes.",
    ),
  );
});
q("iamKey").addEventListener("change", renderActionButtons);
for (const b of buttons)
  b.addEventListener("click", () => {
    if (actionDisabled(b.dataset.act)) return;
    if (b.dataset.act === "ops-fix" && !matchesInvestigatedKey(lab, q("iamKey").value)) {
      actionFeedback(
        "cloudFeedback",
        say(
          "無効化していません。保存したCloudTrailの記録を開き、そこに出ているアクセスキーを選んでください。",
          "No key was deactivated. Open your saved CloudTrail event and select the access key shown there.",
        ),
        "bad",
      );
      return;
    }
    if (b.dataset.act === "ops-fix") actionFeedback("cloudFeedback", "");
    recordOperation(b.dataset.act);
    send(b.dataset.act);
  });
const commandInput = q("consoleInput"),
  commandChoices = q("completions");
let suggestions = [];
const compactKeyboard = matchMedia("(max-width:850px), (hover:none) and (pointer:coarse)");
function showCommand(show) {
  terminal.dataset.commandOpen = String(show);
  q("commandToggle").setAttribute("aria-expanded", String(show));
  q("commandToggle").textContent = show
    ? say("入力欄を閉じる", "Close command input")
    : say("コマンドを入力", "Enter a command");
  if (show) commandInput.focus();
}
q("commandToggle").addEventListener("click", () =>
  showCommand(terminal.dataset.commandOpen !== "true"),
);
function refreshCompletions() {
  suggestions = completions(commandInput.value);
  commandChoices.hidden = !suggestions.length;
  commandChoices.replaceChildren(
    ...suggestions.map((command) => {
      const pick = document.createElement("button");
      pick.type = "button";
      pick.textContent = command;
      pick.addEventListener("click", () => {
        commandInput.value = command;
        refreshCompletions();
        q("consoleForm").querySelector("button").focus({ preventScroll: true });
      });
      return pick;
    }),
  );
}
commandInput.addEventListener("input", refreshCompletions);
commandInput.addEventListener("keydown", (event) => {
  if (
    event.key === "Tab" &&
    !event.shiftKey &&
    !event.altKey &&
    !event.ctrlKey &&
    !event.metaKey &&
    suggestions.length === 1
  ) {
    event.preventDefault();
    commandInput.value = suggestions[0];
    refreshCompletions();
  } else if (event.key === "Escape") {
    commandChoices.hidden = true;
  }
});
function jumpToLogs(eventKey) {
  if (terminalDock) {
    terminalDock.show(true);
    return;
  }
  selectSurface("logs", true);
  if (compactKeyboard.matches) showCommand(false);
  runCommand(typeof eventKey === "string" ? "logs " + eventKey : "logs", true);
  terminal.scrollIntoView({ block: "start" });
  q("output").focus({ preventScroll: true });
}
q("mapWriteLogs").addEventListener("click", () => jumpToLogs(latestWrite(state)?.id));
function editSource() {
  q("sourceWorkspace").hidden = false;
  q("cloudFeedback").hidden = true;
  renderGuide();
  q("chooseBound").focus({ preventScroll: true });
  q("chooseBound").scrollIntoView({ block: "nearest" });
}
function closeSource() {
  q("sourceWorkspace").hidden = true;
  renderGuide();
}
function renderSourceToggle(open) {
  const label = open
    ? say("アプリのコードを閉じる", "Close app code")
    : say("アプリのコードを開く", "Open app code");
  q("cloudFile").textContent = `${open ? "▾" : "▸"} ${label}`;
  q("cloudFile").setAttribute("aria-expanded", String(open));
  q("cloudFile").setAttribute("aria-label", label);
}
q("cloudFile").setAttribute("aria-controls", "sourceWorkspace");
// Only one AWS task is open at a time: any other console button folds the code away.
q("cloudPanel").addEventListener("click", (event) => {
  const button = event.target.closest("button");
  if (!button || button.id === "cloudFile" || button.closest("#sourceWorkspace")) return;
  if (!q("sourceWorkspace").hidden) closeSource();
});
q("cloudFile").addEventListener("click", () =>
  q("sourceWorkspace").hidden ? editSource() : closeSource(),
);
q("chooseBound").addEventListener("click", () => {
  q("sourceEditor").value = patchedSource;
  actionFeedback(
    "cloudFeedback",
    say(
      "検索語を命令として扱わない直し方に変えた。まだ反映はしていない。",
      "The suggested fix treats the search term as data. It has not been deployed yet.",
    ),
  );
  renderGuide();
  q("deployFile").focus({ preventScroll: true });
});
q("sourceEditor").addEventListener("input", renderGuide);
q("deployFile").addEventListener("click", () => runCommand("./deploy.sh"));
function attackNote(meaning) {
  const note = document.createElement("p");
  note.className = "attack-note";
  const badge = document.createElement("strong");
  badge.textContent = say("ハッキング", "Attack");
  note.append(badge, ` ${meaning}`);
  return note;
}
function logList(kind) {
  const list = document.createElement("ol");
  list.className = "log-entries";
  list.setAttribute("aria-label", say("時刻つきの記録", "Timestamped history"));
  const recorded = logEntries(inspect(state, kind, language), language);
  const entries =
    kind === "ops" ? byTime(recorded, operationEntries(myOperations, clockAt, language)) : recorded;
  for (const entry of entries) {
    const item = document.createElement("li");
    if (entry.mine) item.dataset.mine = "";
    const time = document.createElement("time");
    time.textContent = entry.time;
    item.append(time, ` ${entry.text}`);
    if (entry.attack) item.append(attackNote(entry.attack));
    list.append(item);
  }
  return list;
}
function responseRows(rows) {
  return rows.map(([label, detail]) => {
    const item = document.createElement("li");
    const name = document.createElement("strong");
    name.textContent = label;
    item.append(name, `${language === "en" ? ": " : "："}${detail}`);
    return item;
  });
}
function cloudTrailSummary(row) {
  const resource =
    row.resource === "inventory-search"
      ? say("在庫検索", "Inventory search")
      : say("ダッシュボード", "Dashboard");
  return row.operation === "GetFunction"
    ? say(
        `${resource}の関数情報を取得（変更なし）`,
        `Read ${resource} function details (no change)`,
      )
    : say(`${resource}のコードを更新`, `Updated ${resource} code`);
}
function cloudTrailDetails(row, open) {
  const details = document.createElement("details");
  details.dataset.eventId = row.id;
  details.open = open;
  const summary = document.createElement("summary");
  summary.textContent = cloudTrailSummary(row);
  const detailsText = document.createElement("dl");
  for (const [label, value] of [
    [say("AWSの操作名", "AWS operation"), row.operation],
    [say("アクセスキーID", "Access key ID"), row.key],
  ]) {
    const term = document.createElement("dt");
    const definition = document.createElement("dd");
    term.textContent = label;
    definition.textContent = value;
    detailsText.append(term, definition);
  }
  const save = document.createElement("button");
  save.type = "button";
  save.dataset.preserveEvent = row.id;
  save.textContent = say("この操作を調査メモに残す", "Save this operation to investigation notes");
  save.disabled = lab.preserved || !playing();
  const feedback = document.createElement("p");
  feedback.dataset.eventFeedback = "";
  feedback.setAttribute("role", "status");
  details.append(summary, detailsText, save, feedback);
  return details;
}
function investigationRow(row, open) {
  const li = document.createElement("li");
  li.dataset.source = row.source;
  const time = document.createElement("time");
  time.textContent = clockAt(row.t);
  li.append(time);
  if (row.source === "cloudtrail") {
    li.append(" CloudTrail ", cloudTrailDetails(row, open));
  } else if (row.source === "operator") {
    li.append(` ${operationEntries([row], clockAt, language)[0]?.text ?? ""}`);
  } else {
    li.append(
      say(
        ` 冷蔵庫の設定：${row.from}℃ → ${row.to}℃`,
        ` Fridge setting: ${row.from}°C → ${row.to}°C`,
      ),
    );
  }
  return li;
}
function renderAwsEvidence(visible) {
  const evidence = q("awsEvidence");
  evidence.hidden = !visible || practiceMode;
  if (evidence.hidden) return;
  const event = state.checkpoints.find((entry) => entry.stage === "automation");
  tag("awsEvidenceTitle", say("冷蔵庫とAWSの操作履歴", "Fridge and AWS activity"));
  tag(
    "awsEvidenceQuestion",
    say(
      "冷蔵庫の設定とAWSの操作を同じ時系列に並べています。AWSの操作を開くと、CloudTrail（AWSの操作ログ）で使われたキーを確認できます。",
      "Fridge settings and AWS operations share one timeline. Open an AWS operation to see the key that CloudTrail, the AWS activity log, recorded.",
    ),
  );
  const rows = q("awsEvidenceRows");
  const open = new Set(
    [...rows.querySelectorAll("details[open]")].map((row) => row.dataset.eventId),
  );
  const current = document.activeElement;
  const focusId = rows.contains(current) ? current.closest("details")?.dataset.eventId : null;
  const timeline = investigationTimeline(event, investigationRound, myOperations, state.setpoints);
  rows.replaceChildren(...timeline.map((row) => investigationRow(row, open.has(row.id))));
  if (focusId) {
    const detail = [...rows.querySelectorAll("details")].find(
      (row) => row.dataset.eventId === focusId,
    );
    detail?.querySelector("summary")?.focus({ preventScroll: true });
  }
}
q("awsEvidenceRows").addEventListener("click", (event) => {
  const save = event.target.closest("button[data-preserve-event]");
  if (!save || practiceMode || !playing() || !lab.ops || lab.preserved) return;
  const checkpoint = state.checkpoints.find((entry) => entry.stage === "automation");
  if (!checkpoint) return;
  const saved = preserveInvestigation(
    lab,
    investigationRecords(checkpoint, investigationRound),
    save.dataset.preserveEvent,
    checkpoint.t,
  );
  if (!saved) {
    const feedback = save.closest("details").querySelector("[data-event-feedback]");
    feedback.textContent = say(
      "この操作では再発を説明できません。時刻と、在庫検索のコードが変わったかを見直してください。",
      "This operation does not explain the recurrence. Check the time and whether the inventory code changed.",
    );
    return;
  }
  const status = q("awsEvidenceStatus");
  status.hidden = false;
  tag(
    "awsEvidenceStatus",
    say(
      `調査メモ：在庫検索のコード更新に ${lab.evidenceKey} が使われました。IAMでこのキーだけを止めます。`,
      `Investigation note: ${lab.evidenceKey} updated the inventory code. Deactivate only this key in IAM.`,
    ),
  );
  renderAwsEvidence(true);
  controls();
  status.tabIndex = -1;
  status.focus({ preventScroll: true });
});
function renderAwsResponseDebrief(s) {
  const section = q("awsResponseDebrief");
  section.hidden = practiceMode || !s.checkpoints.some((entry) => entry.stage === "automation");
  if (section.hidden) return;
  const heading = document.createElement("h4");
  heading.textContent = say(
    "AWSのインシデント対応と照らし合わせる",
    "How your response maps to AWS guidance",
  );
  const list = document.createElement("ol");
  const contained = [
    s.exposedKeyDisabled
      ? say("該当キーを無効化", "Deactivated the matching key")
      : say("キーは未対処", "Key not contained"),
    s.bucketPrivate
      ? say("S3の公開を停止", "Blocked public access to S3")
      : say("S3は未対処", "S3 not contained"),
  ].join(say("。", ". "));
  list.append(
    ...responseRows([
      [
        say("調査・証拠保全", "Investigate and preserve evidence"),
        lab.preserved
          ? say(
              "再発時刻のLambda変更をCloudTrailで見つけ、操作に使われたキーIDを証拠として記録。本番ならAWSにも早めに連絡する。",
              "You found the Lambda change in CloudTrail and preserved the event with the key ID. In a real incident, open an AWS support case early.",
            )
          : say(
              "今回は変更イベントを保存していません。",
              "You did not save the change event this round.",
            ),
      ],
      [
        say("封じ込め", "Contain"),
        contained +
          say(
            "。公開停止は新たな露出を防ぐ。既出のキーは無効化して止める。",
            ". Blocking public access prevents further exposure. Deactivation stops use of the already-exposed key.",
          ),
      ],
      [
        say("復旧・確認", "Recover and verify"),
        s.verified
          ? say(
              "修正版Lambdaを反映し、冷却と厨房への温度監視が戻ったことを確認。4℃に戻すだけでは復旧にならない。",
              "You restored the fixed Lambda and verified cooling and kitchen monitoring. Resetting to 4°C alone was not recovery.",
            )
          : say(
              "今回は復旧を確認できていません。保存しただけでは復旧になりません。",
              "Recovery was not verified this round. Saving a change is not enough.",
            ),
      ],
    ]),
  );
  const source = document.createElement("a");
  source.href = say(
    "https://aws.amazon.com/jp/blogs/news/what-to-do-when-you-suspect-a-security-event-in-your-aws-account/",
    "https://aws.amazon.com/blogs/security/what-to-do-when-you-suspect-a-security-event-in-your-aws-account/",
  );
  source.textContent = say(
    "AWS公式：セキュリティイベントが疑われる場合の対応",
    "AWS: What to do when you suspect a security event",
  );
  section.replaceChildren(heading, list, source);
}
function renderLogFeedback(isApp) {
  const repeated = state.checkpoints.some((entry) => entry.stage === "automation");
  const title = isApp ? say("アプリの履歴", "App history") : say("AWSの履歴", "AWS history");
  const found = isApp ? !repeated && lab.app : repeated && lab.ops;
  renderAwsEvidence(!isApp);
  let evidence = say(
    "この時刻に、外からの不審な変更は記録されていません。",
    "No suspicious external changes were recorded at this time.",
  );
  if (found) {
    evidence = isApp
      ? say(
          "在庫を検索しただけなのに、冷蔵庫の設定が70℃に変わった。",
          "An inventory search unexpectedly set the fridge to 70°C.",
        )
      : say(
          "修正版を反映した後、70℃に戻るまでに何が変わったか、下の履歴をたどろう。",
          "Follow the activity from your deployment to the moment the setting returned to 70°C.",
        );
  }
  const line = document.createElement("p");
  line.textContent = evidence;
  const heading = document.createElement("strong");
  heading.textContent = isApp ? `${clockAt(incidentTick())} ｜ ${title}` : title;
  const feedback = q("logFeedback");
  feedback.dataset.tone = found ? "good" : "";
  feedback.replaceChildren(heading, line);
  if (isApp) feedback.append(logList("app"));
  feedback.hidden = false;
}
for (const button of document.querySelectorAll("[data-read-log]")) {
  button.addEventListener("click", () => {
    for (const b of document.querySelectorAll("[data-read-log]"))
      b.setAttribute("aria-pressed", String(b === button));
    if (compactKeyboard.matches) showCommand(false);
    runCommand(button.dataset.readLog, true);
    if (!practiceMode && playing() && button.dataset.readLog !== "logs")
      renderLogFeedback(button.dataset.readLog === "cat logs/app.log");
    else renderAwsEvidence(false);
  });
}
q("consoleForm").addEventListener("submit", (e) => {
  e.preventDefault();
  const raw = commandInput.value.trim();
  commandInput.value = "";
  refreshCompletions();
  runCommand(raw);
  if (compactKeyboard.matches) {
    showCommand(false);
    q("output").focus({ preventScroll: true });
  }
});
function commandCool() {
  if (!playing()) {
    print("演習を開始してから操作してください。", "bad");
    return;
  }
  if (state.target === 4) {
    print("設定はすでに4℃です。");
    return;
  }
  send("local-cool");
  print(say("冷蔵庫に4℃を指示しました。", "Sent the 4°C setting to the fridge."), "good");
  tag(
    "investigationHint",
    say(
      "温度が上がり直したら、設定が変わった記録を調べる。",
      "If the temperature rises again, check the setting change history.",
    ),
  );
}
function commandDeploy() {
  if (!playing()) return;
  if (!lab.app) {
    print("まず logs/app.log でアプリ側の原因を調べます。", "bad");
    return;
  }
  if (!lab.login) {
    openPanel("cloud");
    print("AWS演習アカウントへログインしてから、もう一度実行してください。", "bad");
    return;
  }
  if (sourceMode(q("sourceEditor").value) !== "bound-parameters") {
    print("反映できません。SQLの本文と検索語を別々に渡してください。", "bad");
    return;
  }
  if (state.appPolicy === "restricted" && !state.lambdaDrift) {
    print("この版は反映済みです。");
    return;
  }
  const restoringSwap = state.lambdaDrift;
  recordOperation("app-fix");
  send("app-fix");
  q("sourceWorkspace").hidden = true;
  renderGuide();
  print(say("Lambdaを更新しました（模擬）", "Lambda updated in the simulation."), "good");
  actionFeedback(
    "cloudFeedback",
    restoringSwap
      ? say(
          "直した版を反映し直した。すり替えられたLambdaを元に戻した。",
          "The fixed Lambda version is running again.",
        )
      : say(
          "修正を反映した。アプリから勝手に書き換えられる穴を塞いだ。",
          "The fix is deployed. The inventory search no longer changes fridge settings.",
        ),
  );
}
function commandEvent(raw) {
  const id = raw.trim().split(/\s+/).at(-1).toUpperCase();
  const checkpoint = state.checkpoints.find((x) => "EVT-" + String(x.t).padStart(2, "0") === id);
  const source = checkpoint?.stage === "automation" ? "ops" : "app";
  const rows =
    checkpoint || id === "EVT-00"
      ? inspect(state, source, language).filter((line) => line.startsWith(id + " "))
      : [];
  if (!rows.length) print("この通信の記録は見つかりませんでした。");
  for (const row of rows) print(row);
  if (rows.length)
    print(
      "出典：" +
        (source === "ops" ? "logs/aws-changes.log" : "logs/app.log") +
        "。履歴全体を開いて調査を続けられます。",
    );
}
function commandEnglishLogs() {
  const rows = [
    ...logEntries(inspect(state, "app", language), language),
    ...(state.checkpoints.some((entry) => entry.stage === "automation")
      ? logEntries(inspect(state, "ops", language), language)
      : []),
  ];
  const history = byTime(rows, operationEntries(myOperations, clockAt, language)).slice(-5);
  for (const entry of history) print(`${entry.time}  ${entry.text}`);
  if (!history.length) print("No recent activity yet.");
}
function commandLogs() {
  if (!practiceMode && language === "en") return commandEnglishLogs();
  const events = state.log.slice(0, 5).reverse();
  if (!events.length) print("ログはありません。");
  for (const event of events)
    print(clock(Math.floor((event.time * TICK_MS) / 1000)) + "  " + event.title, event.kind);
  const write = latestWrite(state);
  if (write) {
    print(
      write.id +
        " " +
        write.time +
        " ｜ " +
        write.source +
        " ｜ " +
        write.command +
        " ｜ " +
        write.outcome,
      write.blocked ? "good" : "bad",
    );
    const next = write.stage === "automation" ? "cat logs/aws-changes.log" : "cat logs/app.log";
    print("次は " + next + " で、この記録の実行者と権限を確認。");
    tag("investigationHint", "次は " + next + " で " + write.id + " の履歴を照合。");
  } else print("演習を開始してから、設定が変わった記録を探してください。");
}
function commandEvidence(command) {
  if (!playing()) {
    print(say("演習開始後に履歴を調査できます。", "Start the exercise to inspect the logs."));
    return;
  }
  if (command === "ops" && !state.checkpoints.some((x) => x.stage === "automation")) {
    print(
      say(
        "AWSの変更履歴：今回のインシデントにひもづく記録はまだありません。",
        "AWS history: no changes linked to this incident yet.",
      ),
    );
    return;
  }
  for (const row of command === "ops" && !practiceMode ? [] : inspect(state, command, language)) {
    const line = print(row);
    if (command === "app" && !lab.app && row.includes(say("｜データベース｜", "｜Database｜"))) {
      line.setAttribute("data-guide-evidence", "");
    }
  }
  lab[command] = true;
  if (command === "ops" && !practiceMode) renderLogFeedback(false);
  controls();
  tag(
    "investigationHint",
    lab.app && lab.ops
      ? say(
          "履歴を確認済み。対処後は logs で結果を確認。",
          "You have checked both logs. After fixing the issue, use Recent activity to check the result.",
        )
      : say(
          "同じ設定変更でも発信元が違うことがあります。再発したら logs へ。",
          "The same setting can change for different reasons. Check Recent activity if it happens again.",
        ),
  );
}
function runCommand(raw, replace = false) {
  if (!raw) return;
  if (replace) q("output").replaceChildren();
  const command = inquiry(raw);
  if (command === "clear") {
    q("output").replaceChildren();
    return;
  }
  if (practiceMode || !replace) print("❯ " + raw);
  switch (command) {
    case "cool":
      commandCool();
      break;

    case "help":
      print(
        "fridge cool 4   冷蔵庫を4℃に戻す\nls   作業ファイル｜logs   直近の記録\ncat logs/app.log   管理アプリのログ\ncat app/query.js   アプリコード｜edit app/query.js   編集\n./deploy.sh   演習環境に反映",
      );
      break;

    case "root":
      print(
        "app/   アプリのアプリコード\nlogs/  アプリとAWSの調査ログ\ndeploy.sh  演習環境へのデプロイ",
      );
      break;

    case "files":
      print("logs/\n  app.log          アプリのログ\n  aws-changes.log  AWSの変更履歴");
      break;

    case "app-files":
      print("app/query.js");
      break;

    case "source":
      print(q("sourceEditor").value || originalSource);
      print("変更するには edit app/query.js。");
      break;

    case "edit":
      editSource();
      return;

    case "script":
      print("演習専用 deploy.sh：修正内容を検査して模擬環境に反映します。実AWSには接続しません。");
      break;

    case "deploy":
      commandDeploy();
      break;

    case "event":
      commandEvent(raw);
      break;

    case "status":
      print(
        `本体設定 ${state.target}℃ / 庫内 ${state.temp.toFixed(1)}℃ / 厨房 ${connectionReadout(state).sampleLabel}`,
      );
      break;

    case "logs":
      commandLogs();
      break;

    case "ops":
    case "app":
      commandEvidence(command);
      break;
    default:
      print("まず logs。コマンド一覧は help。設定変更は演習コンソールから。", "bad");
  }
  if (replace) q("output").scrollTop = 0;
}
function showResult(s) {
  toolOverlay?.close();
  if (practiceMode) practicePlay.finish();
  const info = roundSummary(s);
  if (!info) return;
  tag("roundResultTitle", info.title);
  tag("roundResultSummary", info.message);
  tag("roundCashLoss", yen(lunchLoss(s).total));
  tag("roundScore", say(`${info.points}点`, `${info.points} pts`));
  q("roundTimeMetric").hidden = info.clearTime === null;
  tag("roundTime", info.clearTime ?? "");
  q("roundDebrief").hidden = practiceMode;
  q("debriefNotReached").hidden = s.checkpoints.some((entry) => entry.stage === "automation");
  renderAwsResponseDebrief(s);
  tag("roundWasteLabel", say("🧊 廃棄", "🧊 Discarded"));
  tag("roundCancelledLabel", say("🧾 注文取消", "🧾 Cancelled"));
  tag("roundWaste", say(`${s.lost}食分`, String(s.lost)));
  tag("roundCancelled", say(`${s.missed}食`, String(s.missed)));
  q("roundChecks").replaceChildren(
    ...info.checks.map(([label, ok], index) => {
      const n = document.createElement("li");
      const unchecked = ok === null || (info.practiceUnchecked && index < info.checks.length - 1);
      let status = say("未完了：", "Not done: ");
      if (unchecked) status = say("未確認：", "Not verified: ");
      else if (ok) status = say("完了：", "Done: ");
      n.textContent = status + label;
      if (!unchecked) n.dataset.tone = ok ? "good" : "bad";
      return n;
    }),
  );
  q("shareFridgeResult").href = resultShareUrl(s, info.points);
  const practice = q("openPractice");
  const unlocked =
    !practiceMode && s.phase === "win" && info.points === 100 && practiceHref !== null;
  practice.hidden = !unlocked;
  const next = q("practiceNext");
  next.hidden = practiceMode;
  if (!next.hidden) {
    next.textContent = say("上級編は準備中です。", "Advanced mode is not available yet.");
    if (practiceHref !== null) {
      next.textContent = unlocked
        ? say(
            "次は上級編。同じ盤面で、Linuxと演習用AWSコンソールを操作します。",
            "Next: use Linux and the simulated AWS console on the same game board.",
          )
        : say("初級で100点を取ると、上級編に進めます。", "Score 100 to unlock advanced mode.");
    }
  }
  if (unlocked) practice.href = `./?lang=${language}&mode=practice`;
  else practice.removeAttribute("href");
  if (!result.open) result.showModal();
  if (s.phase === "win") showPetals(result);
}
let floating = false,
  drag;
const move = (x, y) => {
  terminal.style.left = Math.max(0, Math.min(x, innerWidth - terminal.offsetWidth)) + "px";
  terminal.style.top = Math.max(0, Math.min(y, innerHeight - terminal.offsetHeight)) + "px";
};
const grip = q("floatTerm");
function resetTerminalPosition() {
  if (drag && grip.hasPointerCapture(drag.id)) grip.releasePointerCapture(drag.id);
  drag = null;
  floating = false;
  terminal.classList.remove("floating");
  terminal.removeAttribute("style");
  grip.textContent = say("パネルを移動", "Move panel");
}
grip.addEventListener("click", () => {
  if (drag?.moved) {
    drag = null;
    return;
  }
  floating = !floating;
  terminal.classList.toggle("floating", floating);
  if (floating) move(24, 120);
  else terminal.removeAttribute("style");
  grip.textContent = floating
    ? say("パネルを戻す", "Dock panel")
    : say("パネルを移動", "Move panel");
});
grip.addEventListener("pointerdown", (e) => {
  if (!floating) return;
  drag = {
    id: e.pointerId,
    dx: e.clientX - terminal.offsetLeft,
    dy: e.clientY - terminal.offsetTop,
    x: e.clientX,
    y: e.clientY,
    moved: false,
  };
  grip.setPointerCapture(e.pointerId);
});
grip.addEventListener("pointermove", (e) => {
  if (drag?.id !== e.pointerId) return;
  if (Math.hypot(e.clientX - drag.x, e.clientY - drag.y) > 3) {
    drag.moved = true;
    move(e.clientX - drag.dx, e.clientY - drag.dy);
  }
});
grip.addEventListener("pointercancel", () => {
  drag = null;
});
grip.addEventListener("keydown", (e) => {
  const shift = { ArrowLeft: [-16, 0], ArrowRight: [16, 0], ArrowDown: [0, 16], ArrowUp: [0, -16] }[
    e.key
  ];
  if (!floating || !shift) return;
  e.preventDefault();
  move(terminal.offsetLeft + shift[0], terminal.offsetTop + shift[1]);
});
print("上のログの場所を選ぶか、コマンドを入力。");
render(state);
mountTooltips();
openStory();
mountWorld(q("world"), q("streams"), () => state, { compact: true });
if (practiceMode) {
  window.addEventListener(
    "pagehide",
    () => {
      clearInterval(practiceTimer);
      practiceSession?.stop().catch(() => undefined);
    },
    { once: true },
  );
}
