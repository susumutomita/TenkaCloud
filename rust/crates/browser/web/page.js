// The page around the screens: it starts the host on a thread of its own and carries what the
// screens ask to it.

import { cloud } from "./cloud.js";

const TEXTS = {
  en: {
    title: "Play a cloud competition in this browser",
    lead: "Choose one. The whole competition runs on this page: the server, the screens and a simulated AWS. No account and no installation.",
    limits:
      "Nothing that you enter leaves your browser, and everything ends when you close the page.",
    note: "Runs only in this browser",
    again: "Start over",
    language: "日本語",
    organize: "Organize an event",
    organizeAbout:
      "Create an event, watch the scores and see each team's environment on the organizers' screen.",
    play: "Play",
    open: "Open",
    preparing: "Preparing the competition…",
    downloading: (percent) => `Downloading… ${percent}%`,
    failed: "The competition could not start:",
    participant: "Participant",
    organizer: "Organizer",
    cloud: "AWS console",
    invited: "This invitation works only on this page.",
    join: "Join as this team",
    left: "You signed out. Only this page has the key of this competition.",
    enter: "Sign in again",
  },
  ja: {
    title: "このブラウザの中で、クラウド競技を遊ぶ",
    lead: "1 つ選んでください。サーバーも、画面も、模擬の AWS も、すべてこのページの中で動きます。登録もインストールも要りません。",
    limits: "入力した内容はブラウザの外へ出ません。ページを閉じると、すべて消えます。",
    note: "このブラウザの中だけで動いています",
    again: "最初からやり直す",
    language: "English",
    organize: "大会を開く",
    organizeAbout: "主催者の画面で、イベントを作り、得点とチームごとの環境を見ます。",
    play: "遊ぶ",
    open: "開く",
    preparing: "大会を準備しています…",
    downloading: (percent) => `読み込んでいます… ${percent}%`,
    failed: "大会を始められませんでした:",
    participant: "参加者の画面",
    organizer: "主催者の画面",
    cloud: "AWS コンソール",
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

const words = () => TEXTS[language];
function speak() {
  document.documentElement.lang = language;
  for (const each of document.querySelectorAll("[data-text]"))
    each.textContent = words()[each.dataset.text];
  element("#language").textContent = words().language;
  for (const key of KEPT.language) localStorage.setItem(key, language);
}

const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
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
worker.addEventListener("message", ({ data }) => {
  if (data.received) {
    const part = Math.min(data.received / size, 1);
    element("progress").value = part;
    const text = part < 1 ? words().downloading(Math.floor(part * 100)) : words().preparing;
    element("#waiting p").textContent = text;
    return;
  }
  const { resolve, reject } = waiting.get(data.id);
  waiting.delete(data.id);
  if (data.error) reject(new Error(data.error));
  else resolve(data.value);
});

/** Says something about the screens, with a button to go on. */
function say(about, label, press) {
  const [text, button] = element("#notice").children;
  text.textContent = words()[about];
  button.textContent = words()[label];
  button.onclick = press;
  element("#notice").hidden = false;
}

const tabs = new Map();
let signedOut = false;
function show(name) {
  element("#notice").hidden = true;
  if (name === "organizer" && signedOut) say("left", "enter", enter);
  for (const [each, { button, frame }] of tabs) {
    button.setAttribute("aria-selected", each === name);
    frame.hidden = each !== name;
  }
}
/** A screen of the competition, from its own directory. */
function load(name, place = "") {
  last += 1;
  tabs.get(name).frame.src = `./${name}/?${last}${place}`;
}
function tab(name) {
  const button = document.createElement("button");
  Object.assign(button, { type: "button", role: "tab" });
  button.dataset.text = name;
  button.textContent = words()[name];
  button.addEventListener("click", () => show(name));
  const frame = document.createElement("iframe");
  frame.title = words()[name];
  frame.hidden = true;
  element("nav").append(button);
  document.body.append(frame);
  tabs.set(name, { button, frame });
  return frame;
}

/** Shows an address of the simulated AWS or of the participants here. Others are not from here. */
let visit;
function open(address) {
  const { hostname, pathname, hash } = new URL(address, window.location.href);
  if (hostname === "127.0.0.1" && pathname.startsWith("/_simulator/login")) {
    visit ??= cloud(tab("cloud"), answer, () => language);
    visit(address);
    show("cloud");
    return true;
  }
  if (hostname === "participant.example") {
    if (hash) {
      localStorage.removeItem(KEPT.participant);
      load("participant", hash);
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
  return { answer, copied, open, screen };
};

async function begin(choice) {
  element("#start").hidden = true;
  element("#waiting").hidden = false;
  element("#waiting p").textContent = words().downloading(0);
  try {
    const { organizer, participant } = await send("open", { choice, language });
    sessionStorage.setItem(KEPT.organizer, JSON.stringify(organizer));
    const { token: sessionToken, ...session } = participant;
    localStorage.setItem(KEPT.participant, JSON.stringify({ sessionToken, ...session }));
  } catch (error) {
    element("#waiting p").textContent = `${words().failed} ${error.message}`;
    element("progress").hidden = true;
    return;
  }
  for (const name of ["participant", "organizer"]) {
    tab(name);
    load(name);
  }
  leaves(tabs.get("organizer").frame);
  element("#waiting").hidden = true;
  element("#language").hidden = true;
  element("#again").hidden = false;
  show(choice.organize ? "organizer" : "participant");
}

function offer(catalog) {
  const named = ({ publicCatalog: { i18n, ...own } }) => ({ ...own, ...i18n?.[language] });
  const choice = (name, about, label, chosen) => {
    const button = document.createElement("button");
    button.type = "button";
    for (const [tag, text] of Object.entries({ strong: name, span: about, em: label })) {
      const part = document.createElement(tag);
      part.textContent = text;
      button.append(part);
    }
    button.addEventListener("click", () => begin(chosen));
    return button;
  };
  const problems = [
    ...catalog.stacks.map((problem) => ({ problem, alone: false })),
    ...catalog.battles.map((problem) => ({ problem, alone: true })),
  ];
  const cards = problems.map(({ problem, alone }) => {
    const { name, shortDescription } = named(problem);
    const [about] = shortDescription.split("\n");
    return choice(name, about, words().play, { problem: problem.problemId, alone });
  });
  const { problemId } = problems[0].problem;
  const organize = { problem: problemId, alone: false, organize: true };
  cards.push(choice(words().organize, words().organizeAbout, words().open, organize));
  element("#choices").replaceChildren(...cards);
}

speak();
const catalog = await (await fetch("./catalog.txt")).json();
({ size } = await (await fetch("./size.json")).json());
offer(catalog);
element("#language").addEventListener("click", () => {
  language = language === "ja" ? "en" : "ja";
  speak();
  offer(catalog);
});
const wanted = [...catalog.stacks, ...catalog.battles].find(
  ({ problemId }) => problemId === asked.get("play"),
);
if (wanted) begin({ problem: wanted.problemId, alone: catalog.battles.includes(wanted) });
