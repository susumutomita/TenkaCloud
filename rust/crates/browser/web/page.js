// The page around the screens: it starts the host on a thread of its own and carries what the
// screens ask to it.

import { cloud } from "./cloud.js";
import { clearOldPlays, previewLabel, previewRoute } from "./preview.js";

const TEXTS = {
  en: {
    home: "← Home page",
    homeUrl: "https://tenkacloud.com/?lang=en",
    limits:
      "Nothing that you enter leaves your browser, and everything ends when you close the page.",
    note: "Runs only in this browser",
    again: "Start over",
    preparing: "Preparing the competition…",
    downloading: (percent) => `Downloading… ${percent}%`,
    failed: "The competition could not start.",
    participant: "Participant",
    organizer: "Organizer",
    cloud: "AWS console",
    exercise: "Exercise",
    runtime: "Loading Python",
    opening: "Opening the exercise…",
    error: "Could not open the exercise.",
    invited: "This invitation works only on this page.",
    join: "Join as this team",
    left: "You signed out. Only this page has the key of this competition.",
    enter: "Sign in again",
  },
  ja: {
    home: "← トップページ",
    homeUrl: "https://tenkacloud.com/index.ja.html",
    limits: "入力した内容はブラウザの外へ出ません。ページを閉じると、すべて消えます。",
    note: "このブラウザの中だけで動いています",
    again: "最初からやり直す",
    preparing: "大会を準備しています…",
    downloading: (percent) => `読み込んでいます… ${percent}%`,
    failed: "大会を始められませんでした。",
    participant: "参加者の画面",
    organizer: "主催者の画面",
    cloud: "AWS コンソール",
    exercise: "問題画面",
    runtime: "Python を読み込んでいます",
    opening: "問題画面を開いています…",
    error: "問題画面を開けませんでした。",
    invited: "この招待リンクは、このページの中だけで使えます。",
    join: "このチームで参加する",
    left: "サインアウトしました。この大会の鍵は、このページだけが持っています。",
    enter: "もう一度サインインする",
  },
};

const LANGUAGE = "tenkacloud.portal.locale";
const KEPT = {
  language: [LANGUAGE, "tenkacloud.application-admin.locale"],
  organizer: "TenkaCloud.localHost.organizerSession",
  participant: "TenkaCloud.participant.portalSession",
};

const element = (selector) => document.querySelector(selector);
const asked = new URLSearchParams(window.location.search);
const spoken = asked.get("lang") ?? localStorage.getItem(LANGUAGE) ?? navigator.language;
let language = spoken.startsWith("ja") ? "ja" : "en";
let preview = false;
let previewInfo = null;

const words = () => TEXTS[language];
function label(element, key) {
  element.dataset.text = key;
  element.textContent = words()[key];
}
function speak() {
  document.documentElement.lang = language;
  element("#home").href = words().homeUrl;
  for (const each of document.querySelectorAll("[data-text]"))
    each.textContent = words()[each.dataset.text];
  if (preview) element("#note").textContent = previewLabel(previewInfo, language);
  for (const { frame, button } of tabs.values()) frame.title = button.textContent;
}

let worker;
const waiting = new Map();
let last = 0;
const send = (act, given) =>
  new Promise((resolve, reject) => {
    last += 1;
    waiting.set(last, { resolve, reject });
    worker.postMessage({ id: last, act, given });
  });
const answer = (given) => send("ask", given);

let size;
const progress = document.createElement("div");
progress.setAttribute("role", "status");
progress.hidden = true;
element("header").after(progress);
function loading(state, message) {
  progress.hidden = !state;
  progress.textContent = state === "failed" ? `${words().error} ${message}` : words().opening;
}
function receive({ data }) {
  if (data.python) {
    const { received, total } = data.python;
    const mb = (bytes) => (bytes / 1_000_000).toFixed(2);
    progress.textContent = `${words().runtime}… ${mb(received)} / ${mb(total)} MB`;
    return;
  }
  if (data.received) {
    const part = Math.min(data.received / size, 1);
    element("progress").value = part;
    const text = part < 1 ? words().downloading(Math.floor(part * 100)) : words().preparing;
    element("#progress").textContent = text;
    return;
  }
  const { resolve, reject } = waiting.get(data.id);
  waiting.delete(data.id);
  if (data.error) reject(new Error(data.error));
  else resolve(data.value);
}

/** Says something about the screens, with a button to go on. */
function say(about, action, press) {
  const [text, button] = element("#notice").children;
  label(text, about);
  label(button, action);
  button.onclick = press;
  element("#notice").hidden = false;
}

const tabs = new Map();
let signedOut = false;
function show(name) {
  element("#notice").hidden = true;
  if (name === "organizer") {
    const { frame } = tabs.get(name);
    // A participant should not download the organizer's entire application.
    if (!frame.hasAttribute("src")) {
      localStorage.setItem(KEPT.language[1], language);
      load("organizer");
      leaves(frame);
    }
    if (signedOut) say("left", "enter", enter);
  }
  for (const [each, { button, frame }] of tabs) {
    button.setAttribute("aria-selected", each === name);
    frame.hidden = each !== name;
  }
}
/** A screen of the competition, from its own directory. `place` is what it shows first. */
function load(name, place = "") {
  last += 1;
  tabs.get(name).frame.src = `./${name}/?${last}${place}`;
}
function tab(name) {
  const button = document.createElement("button");
  Object.assign(button, { type: "button", role: "tab" });
  label(button, name);
  button.addEventListener("click", () => show(name));
  const frame = document.createElement("iframe");
  if (preview && (name === "organizer" || name === "participant")) frame.allow = "clipboard-write";
  frame.title = words()[name];
  frame.hidden = true;
  element("nav").append(button);
  document.body.append(frame);
  tabs.set(name, { button, frame });
  return frame;
}

/** Shows an address of the simulated AWS or of the participants here. Others are not from here. */
let visit;
let play;
function open(address) {
  const { hostname, pathname, hash } = new URL(address, window.location.href);
  if (
    /^https:\/\/[a-z0-9]{10}\.execute-api\.ap-northeast-1\.amazonaws\.com\/[a-zA-Z0-9_-]{1,128}\/$/u.test(
      address,
    )
  ) {
    play ??= import("./exercise.js").then(({ exercise }) =>
      exercise(tab("exercise"), answer, () => language, loading),
    );
    play
      .then((start) => {
        show("exercise");
        start(address);
      })
      .catch((error) => loading("failed", error.message));
    return true;
  }
  if (hostname === "127.0.0.1" && pathname.startsWith("/_simulator/login")) {
    visit ??= cloud(tab("cloud"), answer, () => language);
    visit(address);
    show("cloud");
    return true;
  }
  if (hostname === "participant.example") {
    if (hash) {
      localStorage.removeItem(KEPT.participant);
      load("participant", `#/login${hash}`);
    }
    show("participant");
    return true;
  }
  return false;
}

/** Offers the way in that a copied invitation would have been. */
function copied(text) {
  const [address, ...more] = text.match(/https:\/\/participant\.example\/\S*#invite=\S+/gu) ?? [];
  if (!address || more.length) return;
  say("invited", "join", () => open(address));
}

/** Whoever signs out goes to `/login` of a server, and there is none. */
function leaves(frame) {
  frame.addEventListener("load", () => {
    const own = new URL("./organizer/", window.location.href).pathname;
    if (frame.contentDocument?.location.pathname.startsWith(own)) return;
    signedOut = true;
    load("organizer");
    show("organizer");
  });
}
async function enter() {
  sessionStorage.setItem(KEPT.organizer, JSON.stringify(await send("enter")));
  signedOut = false;
  load("organizer");
  show("organizer");
}

window.tenkacloud = (frame) => {
  const named = ([, each]) => each.frame.contentWindow === frame;
  const [screen] = [...tabs].find(named);
  return {
    answer,
    copied,
    open,
    openHere(address) {
      if (!preview) return false;
      const route = previewRoute(address, screen, window.location.origin);
      if (!route) return false;
      if (route.clearParticipant) localStorage.removeItem(KEPT.participant);
      load(route.screen, route.place);
      show(route.screen);
      return true;
    },
    screen,
    preview,
  };
};

async function begin() {
  for (const key of KEPT.language) localStorage.setItem(key, language);
  ({ size, preview = false } = await (await fetch("./size.json")).json());
  worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  worker.addEventListener("message", receive);
  worker.addEventListener("error", (error) => {
    for (const { reject } of waiting.values()) reject(error);
    waiting.clear();
  });
  const { organizer, participant } = await send("open", { language, preview });
  sessionStorage.setItem(KEPT.organizer, JSON.stringify(organizer));
  if (preview) {
    element("#note").classList.add("preview");
    clearOldPlays(localStorage);
    localStorage.removeItem(KEPT.participant);
    sessionStorage.removeItem("TenkaCloud.solo.return");
    // The publisher supplies the exact PR number and commit. A local build has neither.
    const metadata = await fetch("./preview.json").catch(() => null);
    if (metadata?.ok) previewInfo = await metadata.json().catch(() => null);
    speak();
  } else {
    const { token: sessionToken, ...session } = participant;
    localStorage.setItem(KEPT.participant, JSON.stringify({ sessionToken, ...session }));
  }
  tab("participant");
  load("participant", preview ? "#/login" : "#/problems");
  tab("organizer");
  element("#waiting").hidden = true;
  element("#again").hidden = false;
  show(preview ? "organizer" : "participant");
}

speak();
// Each screen has a menu for its language. The words around the screens follow it.
window.addEventListener("storage", ({ key, newValue }) => {
  if (!KEPT.language.includes(key) || !Object.hasOwn(TEXTS, newValue)) return;
  language = newValue;
  speak();
});
element("#progress").textContent = words().downloading(0);
begin().catch(({ message }) => {
  element("#progress").textContent = message ? `${words().failed} ${message}` : words().failed;
  element("progress").hidden = true;
});
