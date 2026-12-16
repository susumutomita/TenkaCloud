import { beginnerStep } from "./beginner-guide.js";
import { COLD, fresh, inspect, latestWrite, TICK_MS } from "./engine.js";
import { mountHeatMap } from "./heat-map.js";
import { teamMessages } from "./incident-feed.js";
import { kitchenHud, lunchLoss } from "./kitchen.js";
import { acceptsInGame, completions, inquiry, mayAct, newLab } from "./lab-workflow.js";
import { applyGameLanguage, foodLabel, say } from "./language.js";
import { byTime, logEntries, operationEntries } from "./log-entries.js";
import { nextHint } from "./next-hint.js";
import { connectionReadout, resultShareUrl, roundSummary, secondsRemaining } from "./outcome.js";
import { showPetals } from "./petals.js";
import { nextSurface } from "./play-cue.js";
import { advanceGame, originalSource, patchedSource, sourceMode } from "./player.js";
import * as practiceConfig from "./practice-config.js";
import { practiceGuide } from "./practice-guide.js";
import { showPracticeStartup } from "./practice-startup.js";
import { setpointRows } from "./setpoint-history.js";
import { mountToolOverlay } from "./tool-overlay.js";
import { mountTooltips } from "./tooltip.js";
import { mountWorld } from "./world.js";

const language = applyGameLanguage(document, location.href);
const q = (id) => document.getElementById(id);
const start = q("start"),
  terminal = q("termPanel"),
  result = q("roundResult");
const { practiceHref } = practiceConfig;
const practiceMode =
  practiceHref !== null && new URL(location.href).searchParams.get("mode") === "practice";
let practiceSession,
  practiceWork,
  practiceTimer,
  cloudVisited = false;
if (!practiceMode) {
  document.body.dataset.playMode = "beginner";
  q("cloudFile").after(q("sourceWorkspace"));
  terminal.querySelector("h2").textContent = "温度が変わった記録";
  terminal.querySelector('[data-read-log="cat logs/app.log"]').textContent = "アプリの履歴を見る";
  terminal.querySelector('[data-read-log="cat logs/aws-changes.log"]').textContent =
    "AWSの履歴を見る";
} else {
  document.body.dataset.playMode = "practice";
  q("logsTabLabel").textContent = say("ターミナル", "Terminal");
  q("logsTab").dataset.tip = say(
    "コマンドを実行して、冷蔵庫の操作やログの調査をします。",
    "Run commands to operate the refrigerator and inspect logs.",
  );
  q("logsTab").querySelector("svg path").setAttribute("d", "M3 5l3 3-3 3M8 11h5");
}
const surfaceTabs = [...q("surfaceTabs").querySelectorAll('[role="tab"]')];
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
  const applied = {
    "app-fix": state.appPolicy === "restricted",
    "ops-fix": state.opsPolicy === "scoped",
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
  tag("labSession", lab.login ? "模擬セッション" : "未ログイン", lab.login ? "good" : "");
  renderCue();
  tag(
    "investigationStatus",
    lab.app || lab.ops
      ? `調査済み：${[lab.app ? "管理アプリ" : "", lab.ops ? "運用変更" : ""].filter(Boolean).join("／")}`
      : "権限を変更する前に、ターミナルで履歴を調査してください。",
  );
  renderActionButtons();
  renderGuide();
}
function renderPracticeGuide() {
  const guide = practiceGuide(state, language);
  const terminalButton = q("practiceOpenTerminal");
  terminalButton.hidden = !guide?.showTerminal || q("kitchenHud").hidden;
  q("nextHint").hidden = !guide;
  tag("nextHintText", guide?.text ?? "");
  tag("nextHintWhy", "");
}
function renderLogin() {
  const login = q("labLogin");
  login.disabled = !playing() || lab.login;
  login.textContent = lab.login ? "ログイン済み" : "ログイン";
  login.setAttribute(
    "aria-label",
    lab.login ? "演習アカウントにログイン済み" : "演習アカウントでログイン",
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
  const rows = setpointRows(state.setpoints, clockAt).map((row) => {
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
  myOperations = [...myOperations, { t: state.t, action }];
}
function renderNextHint(step) {
  q("nextHint").hidden = practiceMode || !playing();
  const hint = nextHint(step, state);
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
    rows = teamMessages(s);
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
        link.textContent = "ログ";
        link.setAttribute("aria-label", "通信 " + x.event + " のログを開く");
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
  if (s.phase === "idle") return "待機中";
  if (s.checkpoints.some((x) => x.stage === "automation")) return "第2ラウンド：AWSの権限";
  return s.appPolicy === "restricted" ? "Lambda更新済み" : "第1ラウンド：管理アプリ";
}
function statusLabel(s) {
  if (s.phase === "idle") return "待機中";
  if (s.phase === "win") return "営業続行";
  if (s.phase === "fail") return "時間切れ";
  if (s.mode === "offline") return "通信断";
  return s.mode === "verified" ? "現地操作" : "対応中";
}
function renderWrite(s) {
  const write = latestWrite(s);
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
        "から冷蔵庫へ ｜ " +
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
function renderCheckFeedback(previous, current) {
  if (!current || current.count <= (previous?.count ?? 0)) return;
  actionFeedback(
    "cloudFeedback",
    current.ok ? `本復旧を完了した。${current.reason}` : `まだ終わっていません。${current.reason}`,
    current.ok ? "good" : "bad",
  );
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
        "S3のパブリックアクセスをブロックした。IAMの一時ポリシーは別の設定です。",
        "S3 public access is blocked. The temporary IAM policy is a separate setting.",
      ),
    );
  if (was.opsPolicy !== "scoped" && s.opsPolicy === "scoped")
    actionFeedback(
      "cloudFeedback",
      say(
        "IAMの一時ポリシーを解除した。実行中のLambdaが修正版か確認しよう。",
        "The temporary IAM policy was removed. Check which Lambda revision is running.",
      ),
    );
}
function renderIncidentBrief(incident) {
  const opening = "ランチ前、冷蔵庫の温度が上がり始めた。食材を守り、営業を続けよう。";
  const message =
    incident.title === opening
      ? say(opening, "The refrigerator is warming up. Keep the food cold and the restaurant open.")
      : incident.title;
  tag("brief", message, incident.kind);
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
  q("fridgeReadout").hidden = s.phase === "idle";
  if (was.phase !== "running" && s.phase === "running") showFridge();
  const x = connectionReadout(s);
  tag("fridgeSetPoint", x.setPoint, s.target !== 4 ? "bad" : "");
  q("fridgeReadout").toggleAttribute("data-burning", s.phase === "running" && s.target !== 4);
  renderTemperature(was, s);
  renderActionFeedback(was, s);
  tag("kitchenTemperature", x.kitchen, x.monitoring ? "good" : "bad");
  tag("kitchenEffect", x.sampleLabel, x.monitoring ? "good" : "bad");
  tag("timer", clock(secondsRemaining(s.t)));
  renderIncidentBrief(s.incident);
  renderWrite(s);
  const finished = s.phase === "win" || s.phase === "fail";
  const statusTone = s.phase === "win" ? "good" : "";
  tag("statusTag", statusLabel(s), s.mode === "offline" ? "bad" : statusTone);
  if (finished && was.phase === "running") showResult(s);
  controls();
  tag("mcuState", `設定 ${s.target}℃`);
  draw(s);
  renderKitchen(s);
  renderTeamChat(s);
  start.hidden = s.phase === "idle";
  start.textContent = playing() ? say("やり直す", "Restart") : say("再挑戦", "Try again");
}
function localClock() {
  if (backup) return;
  send = (k) => {
    if (acceptsInGame(k)) render(advanceGame(state, k));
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
    void launchPractice();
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
  myOperations = [];
  q("output").replaceChildren();
  tag("investigationHint", "❄ 冷蔵庫を4℃に戻す");
  if (result.open) result.close();
  cloudVisited = false;
  selectSurface("fridge");
  controls();
  send("start");
}
start.addEventListener("click", launch);
q("startStory").addEventListener("click", launch);
function openStory() {
  const story = q("openingStory");
  if (!story.open && state.phase === "idle") story.showModal();
}
q("reopenStory").addEventListener("click", openStory);
q("openingStory").addEventListener("cancel", (event) => {
  if (practiceMode && practiceWork) event.preventDefault();
});
q("playAgain").addEventListener("click", launch);
function updatePracticeSetpoint(snapshot) {
  if (snapshot.Setpoint !== "4" && snapshot.Setpoint !== "70") return;
  const target = Number(snapshot.Setpoint);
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

async function launchPractice() {
  if (practiceWork) return;
  practiceWork = true;
  clearInterval(practiceTimer);
  const previousSession = practiceSession;
  practiceSession = undefined;
  if (result.open) result.close();
  resetTerminalPosition();
  render(fresh());
  selectSurface("fridge");
  openStory();
  const button = q("startStory");
  button.disabled = true;
  button.textContent = say("環境を立ち上げています…", "Starting the environment…");
  const startup = showPracticeStartup(document);
  startup.log(
    say("起動を開始", "Startup started"),
    say("演習環境を読み込んでいます", "Loading the exercise"),
  );
  try {
    await previousSession?.stop();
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
        } catch {
          tag(
            "practiceEvidence",
            say("実測を確認できませんでした。", "Could not verify the live reading."),
          );
        } finally {
          practiceWork = false;
        }
      },
      (message, waiting) => startup.log(message, waiting),
    );
    if (result.open) result.close();
    render({ ...advanceGame(fresh(), "start"), practice: true, awaitingSample: true });
    const pulse = () => {
      if (practiceWork || state.phase !== "running") return;
      render(advanceGame(state, "tick"));
      // Console visibility must not control the fridge's telemetry clock.
      if (state.t % 3 === 0) void syncPracticeSetpoint();
    };
    practiceTimer = setInterval(() => void pulse(), TICK_MS);
    startup.finish(true);
    cloudVisited = false;
    selectSurface("fridge");
  } catch {
    startup.log(
      say("環境を準備できませんでした", "Could not prepare the environment"),
      say("起動できませんでした", "Startup failed"),
    );
    startup.finish(false);
    button.textContent = say("もう一度試す", "Try again");
  } finally {
    button.disabled = false;
    practiceWork = false;
  }
}
function applyPracticeEvidence(evidence) {
  const title = evidence.message;
  tag("practiceEvidence", title);
  if (!evidence.progress) return;
  const { app, storage, permissions, service } = evidence.progress;
  const appPolicy = app ? "restricted" : "legacy";
  const opsPolicy = permissions ? "scoped" : "exception";
  const next = {
    ...state,
    target: evidence.target ?? state.target,
    appTarget: evidence.target ?? state.appTarget,
    appPolicy: app === null ? state.appPolicy : appPolicy,
    opsPolicy: permissions === null ? state.opsPolicy : opsPolicy,
    bucketPrivate: storage ?? state.bucketPrivate,
    awaitingSample: app !== true,
    verified: service === true,
    practiceEvidenceChecked: true,
    practiceReadbacks: [app, storage, permissions, service],
    sample: app === true ? { temp: evidence.sample, t: state.t } : state.sample,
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
  selectSurface("logs");
  practiceSession?.focusTerminal();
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
  actionFeedback("cloudFeedback", "演習用のAWSにログインした。ここから設定を直せる。");
});
for (const b of buttons)
  b.addEventListener("click", () => {
    if (!playing() || !mayAct(lab, b.dataset.act)) return;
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
  q("commandToggle").textContent = show ? "入力欄を閉じる" : "コマンドを入力";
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
  selectSurface("logs", true);
  if (practiceMode) {
    terminal.scrollIntoView({ block: "start" });
    return;
  }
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
  const label = open ? "アプリのコードを閉じる" : "アプリのコードを開く";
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
    "検索語を命令として扱わない直し方に変えた。まだ反映はしていない。",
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
  badge.textContent = "ハッキング";
  note.append(badge, ` ${meaning}`);
  return note;
}
function logList(kind) {
  const list = document.createElement("ol");
  list.className = "log-entries";
  list.setAttribute("aria-label", "時刻つきの記録");
  const recorded = logEntries(inspect(state, kind));
  const entries =
    kind === "ops" ? byTime(recorded, operationEntries(myOperations, clockAt)) : recorded;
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
function renderLogFeedback(isApp) {
  const repeated = state.checkpoints.some((entry) => entry.stage === "automation");
  const title = isApp ? "アプリの履歴" : "AWSの履歴";
  const found = isApp ? !repeated && lab.app : repeated && lab.ops;
  let evidence = "この時刻に、外からの不審な変更は記録されていません。";
  if (found) {
    evidence = isApp
      ? "在庫を検索しただけなのに、冷蔵庫の設定が70℃に変わった。"
      : "運用ロールに残った一時的な権限で、冷蔵庫を操作するLambdaが書き換えられた。";
  }
  const line = document.createElement("p");
  line.textContent = evidence;
  const heading = document.createElement("strong");
  heading.textContent = `${clockAt(incidentTick())} ｜ ${title}`;
  const feedback = q("logFeedback");
  feedback.dataset.tone = found ? "good" : "";
  feedback.replaceChildren(heading, line, logList(isApp ? "app" : "ops"));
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
  print("冷蔵庫に4℃を指示しました。", "good");
  tag("investigationHint", "温度が上がり直したら、設定が変わった記録を調べる。");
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
  print("Lambdaを更新しました（模擬）", "good");
  actionFeedback(
    "cloudFeedback",
    restoringSwap
      ? "直した版を反映し直した。すり替えられたLambdaを元に戻した。"
      : "修正を反映した。アプリから勝手に書き換えられる穴を塞いだ。",
  );
}
function commandEvent(raw) {
  const id = raw.trim().split(/\s+/).at(-1).toUpperCase();
  const checkpoint = state.checkpoints.find((x) => "EVT-" + String(x.t).padStart(2, "0") === id);
  const source = checkpoint?.stage === "automation" ? "ops" : "app";
  const rows =
    checkpoint || id === "EVT-00"
      ? inspect(state, source).filter((line) => line.startsWith(id + " "))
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
function commandLogs() {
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
    print("演習開始後に履歴を調査できます。");
    return;
  }
  if (command === "ops" && !state.checkpoints.some((x) => x.stage === "automation")) {
    print("AWSの変更履歴：今回のインシデントにひもづく記録はまだありません。");
    return;
  }
  for (const row of inspect(state, command)) {
    const line = print(row);
    if (command === "app" && !lab.app && row.includes("｜データベース｜")) {
      line.setAttribute("data-guide-evidence", "");
    }
  }
  lab[command] = true;
  controls();
  tag(
    "investigationHint",
    lab.app && lab.ops
      ? "履歴を確認済み。対処後は logs で結果を確認。"
      : "同じ設定変更でも発信元が違うことがあります。再発したら logs へ。",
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
