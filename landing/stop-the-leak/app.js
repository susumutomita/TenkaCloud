import { COPY } from "./copy.js?v=fac72cd656";
import { policyFor, SCOPES } from "./exercise-server.js?v=fac72cd656";
import { openSession } from "./session.js?v=fac72cd656";

const byId = (id) => document.getElementById(id);
// The rule in force comes first; the rest are listed without hinting at the right one.
const RULE_ORDER = ["all", "deny", "observed", "owner", "throttle", "off"].filter((scope) =>
  SCOPES.includes(scope),
);

const LOCALES = Object.keys(COPY);
/** The page whose static text, and so whose link preview, is in this language. */
const pathOf = (locale) => `/stop-the-leak/${locale === "ja" ? "" : `${locale}/`}`;

/** A link that names a language wins, then the page's own language, then the browser's. */
function firstLanguage() {
  const asked = new URL(location.href).searchParams.get("lang");
  const preferred = (navigator.languages ?? []).map((tag) => tag.slice(0, 2).toLowerCase());
  const fixed = document.documentElement.dataset.staticLang;
  return [asked, fixed, ...preferred].find((locale) => LOCALES.includes(locale)) ?? "en";
}

let lang = firstLanguage();
let session = null;
let view = freshView();

function freshView() {
  return {
    ready: false,
    busy: false,
    lost: false,
    sawOwn: false,
    sawLeak: false,
    scope: "all",
    chosen: "all",
    tries: [],
    changed: false,
    answer: null,
    result: null,
    verifying: false,
  };
}

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}
function announce(text) {
  byId("live").textContent = text;
}

/** Say what the person can see, from the server's answer alone. */
function sightOf(answer) {
  const { target, status, body } = answer;
  if (status === 200) return body.ownerId === "a" ? "self200" : "other200";
  if (target === "self") return "selfNo";
  return status === 403 ? "other403" : "otherNo";
}

function answerView(answer, t) {
  const sight = sightOf(answer);
  const good = sight === "self200" || sight === "other403";
  const root = element("div", undefined, `answer-card ${good ? "good" : "bad"}`);
  root.append(
    element("p", t.asked, "asked"),
    element("code", `${answer.request.slice(0, 24)}…`, "request"),
    element("p", t.status[answer.status], "status"),
  );
  if (answer.status === 200) {
    const card = element("div", undefined, "record");
    card.append(element("p", t.recordOf[answer.body.ownerId], "owner"));
    const list = element("dl");
    for (const [field, label] of Object.entries(t.fields))
      list.append(element("dt", label), element("dd", answer.body[field]));
    card.append(list);
    root.append(card);
  }
  root.append(element("p", t.seen[sight], "sight"));
  const raw = element("details");
  const text = element("pre", `${answer.request}\n${JSON.stringify(answer.body, null, 2)}`);
  text.tabIndex = 0;
  raw.append(element("summary", t.raw), text);
  root.append(raw);
  return root;
}

/** Explain a failed check from what was observed, never from the name of the chosen rule. */
function reasons(result, t) {
  if (!result.observed) return [t.notObserved];
  const own = result.checks.filter((check) => check.actor === check.owner && !check.ok);
  const other = result.checks.filter((check) => check.actor !== check.owner);
  const lines = [];
  if (other.some((check) => check.status === 200)) lines.push(t.leakRemains);
  else if (other.some((check) => check.status !== 403)) lines.push(t.stopped);
  if (own.length) lines.push(own.every((check) => check.fresh) ? t.ownFreshBlocked : t.ownBlocked);
  return lines;
}

function resultTable(result, t) {
  const table = element("table");
  table.append(element("caption", t.tableCaption));
  const head = element("tr");
  for (const label of [t.who, t.known, t.fresh]) {
    const cell = element("th", label);
    cell.scope = "col";
    head.append(cell);
  }
  table.append(head);
  for (const pair of ["aa", "ab", "ba", "bb"]) {
    const row = element("tr");
    const name = element("th", t.pair[pair]);
    name.scope = "row";
    row.append(name);
    for (const fresh of [false, true]) {
      const check = result.checks.find(
        (item) => item.actor + item.owner === pair && item.fresh === fresh,
      );
      const cell = element("td", undefined, check.ok ? "ok" : "ng");
      const mark = element("span", check.ok ? "✓" : "×", "mark");
      mark.setAttribute("aria-label", check.ok ? t.cellOk : t.cellBad);
      mark.setAttribute("role", "img");
      cell.append(mark, element("span", `${t.cell[check.status]} ${check.status}`));
      row.append(cell);
    }
    table.append(row);
  }
  return table;
}

function resultView(result, t) {
  const root = element("div", undefined, `verdict ${result.passed ? "good" : "bad"}`);
  const title = element("h3", result.passed ? t.passed : t.failed);
  title.id = "result-title";
  title.tabIndex = -1;
  root.append(title);
  if (!result.passed) {
    for (const line of reasons(result, t)) root.append(element("p", line));
    root.append(element("p", t.retry));
  }
  root.append(resultTable(result, t));
  return root;
}

function renderRules(t) {
  const focused = document.activeElement?.name === "rule";
  byId("rule-options").replaceChildren(
    ...RULE_ORDER.map((scope) => {
      const label = element("label");
      const input = element("input");
      input.type = "radio";
      input.name = "rule";
      input.value = scope;
      input.checked = view.chosen === scope;
      input.addEventListener("change", () => {
        view.chosen = scope;
        renderNext();
      });
      const text = element("span", t.rules[scope]);
      label.append(input, text);
      if (view.scope === scope) label.append(element("span", t.current, "tag"));
      return label;
    }),
  );
  if (focused) document.querySelector('input[name="rule"]:checked')?.focus();
}

function nextStep() {
  if (!view.sawOwn) return "read-self";
  if (!view.sawLeak) return "read-other";
  if (view.chosen !== view.scope) return "apply";
  if (!view.changed || (view.result && !view.result.passed)) return "rules";
  return view.result ? "" : "verify";
}

/** What a person may post: how many checks it took, never which rule passed. */
function renderShare(t) {
  const url = `https://tenkacloud.com${pathOf(lang)}`;
  const line = `${t.shareName} ${view.tries.map((passed) => (passed ? "🟩" : "🟥")).join("")}`;
  const text = `${line}\n${t.shareHook}`;
  byId("share-text").textContent = `${text}\n${url}`;
  const query = (values) => new URLSearchParams(values).toString().replaceAll("+", "%20");
  const links = {
    x: `https://x.com/intent/post?${query({ text, url })}`,
    reddit: `https://www.reddit.com/submit?${query({ url, title: `${t.shareName}: ${t.shareHook}` })}`,
    linkedin: `https://www.linkedin.com/sharing/share-offsite/?${query({ url })}`,
  };
  for (const [site, href] of Object.entries(links)) {
    byId(`share-${site}`).href = href;
    byId(`share-${site}`).textContent = t.shareOn[site];
  }
}

async function copyShare() {
  const text = byId("share-text");
  try {
    await navigator.clipboard.writeText(text.textContent);
    byId("share-copy").textContent = COPY[lang].shareCopied;
    announce(COPY[lang].shareCopied);
  } catch {
    // No clipboard here: leave the text selected so that it can be copied by hand.
    getSelection().selectAllChildren(text);
  }
}

/** The next useful control is the only emphasized one, so there is always one obvious step. */
function renderNext() {
  const idle = view.ready && !view.busy && !view.lost;
  for (const id of ["read-self", "read-other", "verify"]) byId(id).disabled = !idle;
  byId("rules").disabled = !idle;
  byId("apply").disabled = !idle || view.chosen === view.scope;
  byId("applied").hidden = !view.changed || view.chosen !== view.scope;
  const next = nextStep();
  for (const id of ["read-self", "read-other", "rules", "apply", "verify"])
    byId(id).classList.toggle("primary", id === next);
}

function render() {
  const t = COPY[lang];
  document.documentElement.lang = lang;
  document.title = t.pageTitle;
  for (const node of document.querySelectorAll("[data-t]")) node.textContent = t[node.dataset.t];
  for (const locale of LOCALES) byId(locale).setAttribute("aria-pressed", String(lang === locale));
  // The rest of the site is in Japanese and English.
  const site = lang === "ja" ? "ja" : "en";
  const top = site === "ja" ? "/?lang=ja" : "/index.en.html";
  byId("home").href = top;
  byId("games").href = `/portal-demo/?demo=1&goto=${encodeURIComponent(`/problems?lang=${site}`)}`;
  byId("next-host").href =
    `/docs/getting-started/${site === "ja" ? "" : "index.en.html"}#local-start`;
  byId("next-compare").href = `${top}#environments`;

  const observed = view.sawOwn && view.sawLeak;
  byId("lost").hidden = !view.lost;
  byId("step-1-done").hidden = !observed;
  byId("step-2-locked").hidden = observed;
  byId("step-2-body").hidden = !observed;
  byId("step-3-locked").hidden = view.changed;
  byId("step-3-body").hidden = !view.changed;
  byId("answer-empty").hidden = Boolean(view.answer);
  byId("answer-body").hidden = !view.answer;
  byId("answer-body").replaceChildren(...(view.answer ? [answerView(view.answer, t)] : []));
  byId("result").hidden = !view.result;
  byId("result").replaceChildren(...(view.result ? [resultView(view.result, t)] : []));
  byId("learning").hidden = !view.result?.passed;
  byId("policy").textContent = JSON.stringify(policyFor("owner").rules, null, 2);
  if (view.verifying) byId("verify").textContent = t.verifying;
  renderShare(t);
  renderRules(t);
  renderNext();
}

/** No answer means no verdict: drop the result, end the server and offer a new one. */
function lose(mine) {
  if (mine !== session || view.lost) return;
  Object.assign(view, { lost: true, busy: false, verifying: false, result: null });
  mine?.close();
  render();
  byId("lost-restart").focus();
}

/** Run one operation at a time, then put the focus where the next action is. */
async function act(operation) {
  if (!view.ready || view.busy || view.lost) return;
  const mine = session;
  view.busy = true;
  render();
  try {
    const after = await operation(mine);
    if (mine !== session) return;
    Object.assign(view, { busy: false, verifying: false });
    render();
    after();
  } catch {
    lose(mine);
  }
}

const reveal = (id) => {
  const node = byId(id);
  node.focus({ preventScroll: true });
  const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
  node.scrollIntoView({ block: "nearest", behavior: calm ? "auto" : "smooth" });
};

function read(target) {
  const button = target === "self" ? "read-self" : "read-other";
  return act(async (server) => {
    const answer = await server.send("read", { target });
    const state = await server.send("state");
    Object.assign(view, { sawOwn: state.sawOwn, sawLeak: state.sawLeak });
    view.answer = { ...answer, target };
    const t = COPY[lang];
    announce(`${t.status[answer.status]} ${t.seen[sightOf(view.answer)]}`);
    return () => {
      byId(button).focus({ preventScroll: true });
      byId("answer-body").scrollIntoView({ block: "nearest" });
    };
  });
}

function apply() {
  return act(async (server) => {
    const scope = view.chosen;
    view.result = null;
    await server.send("policy", { scope });
    Object.assign(view, { scope, changed: true, answer: null });
    announce(COPY[lang].applied);
    return () => reveal("verify");
  });
}

function verify() {
  return act(async (server) => {
    Object.assign(view, { result: null, verifying: true });
    render();
    view.result = await server.send("verify");
    // The first pass ends the record; checking again afterwards does not rewrite it.
    if (view.tries.at(-1) !== true) view.tries.push(view.result.passed);
    return () => reveal("result-title");
  });
}

async function start() {
  session?.close();
  session = null;
  view = freshView();
  render();
  let mine = null;
  try {
    mine = openSession(lang, { onLost: () => lose(mine) });
    session = mine;
    await mine.started;
    if (mine !== session) return;
    view.ready = true;
    render();
  } catch {
    // The browser could not run the worker at all, or its first answer never came.
    lose(mine);
  }
}

async function restart() {
  await start();
  if (!view.ready) return;
  announce(COPY[lang].restarted);
  byId("read-self").focus();
  scrollTo({ top: 0 });
}

/** Keep the address on the page whose link preview matches what is on screen. */
function settleAddress(query = "") {
  history.replaceState(null, "", `${pathOf(lang)}${query}`);
}

function language(next) {
  if (next === lang) return;
  lang = next;
  settleAddress(lang === "ja" ? "?lang=ja" : "");
  // Untouched exercises restart so the fictional records match the page's language; once
  // someone has started, their progress matters more than the language of the names.
  if (view.answer || view.sawOwn || view.sawLeak || view.changed) render();
  else start();
}

if (lang !== "ja") settleAddress();
for (const locale of LOCALES) byId(locale).addEventListener("click", () => language(locale));
byId("read-self").addEventListener("click", () => read("self"));
byId("read-other").addEventListener("click", () => read("other"));
byId("apply").addEventListener("click", apply);
byId("verify").addEventListener("click", verify);
byId("share-copy").addEventListener("click", copyShare);
byId("restart").addEventListener("click", restart);
byId("lost-restart").addEventListener("click", restart);
start();
