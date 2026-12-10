import { beginnerStep } from "./beginner-guide.js";
import { COLD, fresh, inspect, latestWrite, TICK_MS } from "./engine.js";
import { mountHeatMap } from "./heat-map.js";
import { teamMessages } from "./incident-feed.js";
import { kitchenHud, lunchLoss } from "./kitchen.js";
import { acceptsInGame, completions, inquiry, mayAct, newLab } from "./lab-workflow.js";
import { connectionReadout, resultShareUrl, roundSummary, secondsRemaining } from "./outcome.js";
import { nextSurface } from "./play-cue.js";
import { advanceGame, originalSource, patchedSource, sourceMode } from "./player.js";
import { practiceHref } from "./practice-config.js";
import { showPracticeStartup } from "./practice-startup.js";
import { mountWorld } from "./world.js";

const q = (id) => document.getElementById(id);
const start = q("start"),
  terminal = q("termPanel"),
  result = q("roundResult");
const practiceMode =
  practiceHref !== null && new URL(location.href).searchParams.get("mode") === "practice";
let practiceSession,
  practiceWork,
  practiceTimer,
  cloudVisited = false;
if (!practiceMode) {
  document.body.dataset.playMode = "beginner";
  q("cloudControls").append(q("sourceWorkspace"));
  terminal.querySelector("h2").textContent = "温度が変わった記録";
  terminal.querySelector('[data-read-log="cat logs/app.log"]').textContent = "アプリの履歴を見る";
  terminal.querySelector('[data-read-log="cat logs/aws-changes.log"]').textContent =
    "AWSの履歴を見る";
}
const surfaceTabs = [...q("surfaceTabs").querySelectorAll('[role="tab"]')];
function selectSurface(name, focus = false) {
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
  renderGuide();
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
  send,
  backup;
const playing = () => state.phase === "running";
function tag(id, text, tone = "") {
  const n = q(id);
  if (n.textContent !== String(text)) n.textContent = text;
  n.dataset.tone = tone;
}
// One consequence, next to the control that caused it. Never lock play behind the explanation.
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
    return;
  }
  q("labSignIn").hidden = lab.login;
  q("cloudControls").hidden = !lab.login;
  q("labLogin").disabled = !playing();
  q("cloudFile").hidden =
    !playing() || !lab.app || (state.appPolicy === "restricted" && !state.lambdaDrift);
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
function renderActionButtons() {
  for (const b of buttons) {
    const k = b.dataset.act;
    b.hidden =
      (k === "app-fix" && !lab.app) || ((k === "ops-fix" || k === "bucket-private") && !lab.ops);
    b.disabled = actionDisabled(k);
  }
}
function renderCue() {
  const cue = nextSurface(state, lab);
  const canCool = playing() && state.target !== 4;
  q("sendCold").hidden = !canCool;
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
function renderIncidentRecord(beforeRecurrence) {
  const recurrence = state.checkpoints.find((entry) => entry.stage === "automation");
  const record = q("incidentRecord");
  record.hidden = practiceMode || !playing();
  if (!record.hidden) {
    const incidentTick = recurrence?.t ?? 0;
    const incidentKey = recurrence ? "recurrence" : "opening";
    if (record.dataset.incident !== incidentKey) {
      record.dataset.incident = incidentKey;
      for (const button of terminal.querySelectorAll("[data-read-log]"))
        button.setAttribute("aria-pressed", "false");
      actionFeedback("logFeedback", "");
    }
    tag("incidentTime", clock(Math.floor((incidentTick * TICK_MS) / 1000)));
  } else {
    delete record.dataset.incident;
  }
  q("newLogSignal").hidden = practiceMode || !playing() || beforeRecurrence || lab.ops;
}
function renderBeginnerNavigation(beforeRecurrence, selector) {
  if (practiceMode) return;
  const active = surfaceTabs.find((tab) => tab.getAttribute("aria-selected") === "true");
  const selection = active.dataset.surface;
  const containment = !beforeRecurrence && (!state.bucketPrivate || state.opsPolicy !== "scoped");
  q("arena").toggleAttribute("data-needs-containment", containment);
  const hasEvidence = beforeRecurrence ? lab.app : lab.ops;
  const needsCoolingAfterRepair =
    beforeRecurrence && state.appPolicy === "restricted" && state.target !== 4;
  const nextByZone = {
    fridge: selector === "[data-act='check']" ? "aws" : "logs",
    logs: hasEvidence && !needsCoolingAfterRepair ? "aws" : "fridge",
    aws: selector === "#sendCold" || needsCoolingAfterRepair ? "fridge" : "logs",
  };
  for (const tab of surfaceTabs)
    tab.hidden = tab !== active && tab.dataset.surface !== nextByZone[selection];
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
  renderBeginnerNavigation(beforeRecurrence, selector);
  renderIncidentRecord(beforeRecurrence);
  const editOpen = !q("sourceWorkspace").hidden;
  q("cloudFile").toggleAttribute("data-edit-open", editOpen);
  q("deployFile").hidden =
    !practiceMode && editOpen && sourceMode(q("sourceEditor").value) !== "bound-parameters";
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
    row.setAttribute(
      "aria-label",
      food.name + "：残り" + food.stock + "、提供" + food.served + "、廃棄" + food.lost + "食",
    );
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
  q("cashLoss").setAttribute("aria-label", "損失 " + hud.total.toLocaleString("ja-JP") + "円");
  q("impactIcons").hidden = !(hud.missed || hud.mentions || hud.supplier);
  q("orderNote").hidden = !hud.missed;
  q("orderNote").setAttribute("aria-label", "注文を" + hud.missed + "食取り消し");
  tag("orderCount", hud.missed);
  q("supplierNote").hidden = !hud.supplier;
  q("serviceFeed").hidden = !hud.mentions;
  q("serviceFeed").setAttribute("aria-label", "営業への影響 " + hud.mentions + "件");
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
  let direction = ["→", "横ばい", ""];
  if (delta > 0) direction = ["↑", "上昇中", "bad"];
  else if (delta < 0) direction = ["↓", "下降中", "good"];
  const tone = current.temp > COLD ? "bad" : "good";
  tag("localTemperature", `${displayed}℃`, tone);
  tag("temperatureTrend", direction[0], direction[2]);
  q("temperatureTrend").setAttribute("aria-label", direction[1]);
  tag("terminalDegrees", `🌡 ${displayed}℃`, tone);
}
function renderActionFeedback(was, s) {
  if (was.phase !== "running" || s.phase !== "running") return;
  const recurring =
    !was.checkpoints.some((entry) => entry.stage === "automation") &&
    s.checkpoints.some((entry) => entry.stage === "automation");
  if (recurring) {
    actionFeedback("cloudFeedback", "");
    actionFeedback("logFeedback", "");
    actionFeedback("fridgeFeedback", "また70℃に。今度はどこから？ ログに新しい記録がある。", "bad");
  } else if (was.target !== 4 && s.target === 4 && s.localReset) {
    actionFeedback(
      "fridgeFeedback",
      s.appPolicy !== "restricted" || s.lambdaDrift || s.opsPolicy !== "scoped"
        ? "設定を4℃に戻した。次はログで、誰が温度を変えたか調べよう。"
        : "設定を4℃に戻した。庫内が冷え始める。",
    );
  }
  if (!was.bucketPrivate && s.bucketPrivate)
    actionFeedback("cloudFeedback", "ファイルの公開を止めた。手に渡ったキーはまだ使える。");
  if (was.opsPolicy !== "scoped" && s.opsPolicy === "scoped")
    actionFeedback("cloudFeedback", "古いキーを無効にした。これ以上はそのキーで変更できない。");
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
  renderTemperature(was, s);
  renderActionFeedback(was, s);
  tag("kitchenTemperature", x.kitchen, x.monitoring ? "good" : "bad");
  tag("kitchenEffect", x.sampleLabel, x.monitoring ? "good" : "bad");
  tag("timer", clock(secondsRemaining(s.t)));
  tag("brief", s.incident.title, s.incident.kind);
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
  start.textContent = playing() ? "やり直す" : "再挑戦";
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
  for (const id of ["fridgeFeedback", "logFeedback", "cloudFeedback"]) actionFeedback(id, "");
  q("mapWrite").open = false;
  q("consoleInput").value = "";
  refreshCompletions();
  showCommand(false);
  for (const b of document.querySelectorAll("[data-read-log]"))
    b.setAttribute("aria-pressed", "false");
  lab = newLab();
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
q("playAgain").addEventListener("click", launch);
function updatePracticeSetpoint(snapshot) {
  if (snapshot.Setpoint !== "4" && snapshot.Setpoint !== "70") return;
  const target = Number(snapshot.Setpoint);
  if (target !== state.target) render({ ...state, target, appTarget: target });
}

async function launchPractice() {
  if (practiceWork) return;
  const button = q("startStory");
  button.disabled = true;
  button.textContent = "環境を立ち上げています…";
  const startup = showPracticeStartup(document);
  startup.log("起動を開始", "演習環境を読み込んでいます");
  practiceWork = true;
  let sampleInFlight = false;
  try {
    if (practiceSession) {
      clearInterval(practiceTimer);
      await practiceSession.stop();
      practiceSession = undefined;
    }
    const path = new URL("shared-practice.mjs", new URL(practiceHref, location.href));
    const runtime = await import(path.href);
    practiceSession = await runtime.startSharedPractice(
      document,
      async () => {
        if (practiceWork || state.phase !== "running") return;
        practiceWork = true;
        try {
          applyPracticeEvidence(await practiceSession.verify());
        } catch {
          tag("practiceEvidence", "実測を確認できませんでした。");
        } finally {
          practiceWork = false;
        }
      },
      (message, waiting) => startup.log(message, waiting),
    );
    const commandInput = q("practiceCommand");
    const transcript = q("practiceLinuxTerminal");
    if (commandInput?.form && transcript) {
      commandInput.placeholder = "コマンドを入力（例: ls）";
      transcript.before(commandInput.form);
    }
    if (result.open) result.close();
    render({ ...advanceGame(fresh(), "start"), practice: true, awaitingSample: true });
    const pulse = async () => {
      if (practiceWork || state.phase !== "running") return;
      render(advanceGame(state, "tick"));
      if (
        sampleInFlight ||
        state.t % 3 !== 0 ||
        !q("cloudPanel").hidden ||
        state.phase !== "running"
      )
        return;
      const session = practiceSession;
      sampleInFlight = true;
      try {
        const snapshot = await session.read();
        if (session !== practiceSession || practiceWork || state.phase !== "running") return;
        updatePracticeSetpoint(snapshot);
      } catch {
        // No fresh reading: retain the prior state, never infer a repair.
      } finally {
        sampleInFlight = false;
      }
    };
    practiceTimer = setInterval(() => void pulse(), TICK_MS);
    startup.finish(true);
    cloudVisited = false;
    selectSurface("fridge");
  } catch {
    startup.log("環境を準備できませんでした", "起動できませんでした");
    startup.finish(false);
    button.textContent = "もう一度試す";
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
  const next = {
    ...state,
    target: evidence.target,
    appTarget: evidence.target,
    appPolicy: app ? "restricted" : "legacy",
    opsPolicy: permissions ? "scoped" : "exception",
    bucketPrivate: storage,
    awaitingSample: !app,
    verified: service,
    sample: app ? { temp: evidence.sample, t: state.t } : state.sample,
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
  controls();
  actionFeedback("cloudFeedback", "演習用のAWSにログインした。ここから設定を直せる。");
});
for (const b of buttons)
  b.addEventListener("click", () => {
    if (playing() && mayAct(lab, b.dataset.act)) send(b.dataset.act);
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
    q("practiceLinuxTerminal")?.focus({ preventScroll: true });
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
q("cloudFile").addEventListener("click", editSource);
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
function renderLogFeedback(isApp) {
  const repeated = state.checkpoints.some((entry) => entry.stage === "automation");
  const title = isApp ? "アプリの履歴" : "AWSの履歴";
  const found = isApp ? !repeated && lab.app : repeated && lab.ops;
  let evidence = "この時刻に該当する変更はありません。";
  if (found) {
    evidence = isApp
      ? "在庫を検索しただけなのに、冷蔵庫の設定が70℃に変わった。"
      : "古いデプロイ用キーで、冷蔵庫を操作するLambdaが書き換えられた。";
  }
  const line = document.createElement("p");
  line.textContent = evidence;
  const heading = document.createElement("strong");
  heading.textContent = `${q("incidentTime").textContent} ｜ ${title}`;
  const feedback = q("logFeedback");
  feedback.dataset.tone = found ? "good" : "";
  feedback.replaceChildren(heading, line);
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
  send("app-fix");
  q("sourceWorkspace").hidden = true;
  renderGuide();
  print("Lambdaを更新しました（模擬）", "good");
  actionFeedback("cloudFeedback", "修正を反映した。アプリから勝手に書き換えられる穴を塞いだ。");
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
  const info = roundSummary(s);
  if (!info) return;
  tag("roundResultTitle", info.title);
  tag("roundResultSummary", info.message);
  tag("roundCashLoss", yen(lunchLoss(s).total));
  tag("roundScore", `${info.points}点`);
  q("roundTimeMetric").hidden = info.clearTime === null;
  tag("roundTime", info.clearTime ?? "");
  q("roundDebrief").hidden = practiceMode;
  q("debriefNotReached").hidden = s.checkpoints.some((entry) => entry.stage === "automation");
  tag("roundWaste", `${s.lost}食分`);
  tag("roundCancelled", `${s.missed}食`);
  q("roundChecks").replaceChildren(
    ...info.checks.map(([label, ok]) => {
      const n = document.createElement("li");
      n.textContent = (ok ? "完了：" : "未完了：") + label;
      n.dataset.tone = ok ? "good" : "bad";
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
    next.textContent = "上級編は準備中です。";
    if (practiceHref !== null) {
      next.textContent = unlocked
        ? "次は上級編。同じ盤面で、Linuxと演習用AWSコンソールを操作します。"
        : "初級で100点を取ると、上級編に進めます。";
    }
  }
  if (unlocked) practice.href = "./?mode=practice";
  else practice.removeAttribute("href");
  if (!result.open) result.showModal();
}
let floating = false,
  drag;
const move = (x, y) => {
  terminal.style.left = Math.max(0, Math.min(x, innerWidth - terminal.offsetWidth)) + "px";
  terminal.style.top = Math.max(0, Math.min(y, innerHeight - terminal.offsetHeight)) + "px";
};
const grip = q("floatTerm");
grip.addEventListener("click", () => {
  if (drag?.moved) {
    drag = null;
    return;
  }
  floating = !floating;
  terminal.classList.toggle("floating", floating);
  if (floating) move(24, 120);
  else terminal.removeAttribute("style");
  grip.textContent = floating ? "パネルを戻す" : "パネルを移動";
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
openStory();
mountWorld(q("world"), q("streams"), () => state, { compact: true });
if (practiceMode) {
  document.body.dataset.playMode = "practice";
  q("openingDescription").lastElementChild.textContent =
    "上級では実Linuxのログと演習用AWSコンソールを使います。";
  window.addEventListener(
    "pagehide",
    () => {
      clearInterval(practiceTimer);
      practiceSession?.stop().catch(() => undefined);
    },
    { once: true },
  );
}
