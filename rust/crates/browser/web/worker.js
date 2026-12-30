// The thread of the host, so that the page around it never waits.

import { port, report } from "./platform.js";
import { initialPlace, prepare, register } from "./players.js";
import load, { openHost } from "./service.js";

const ORIGINS = {
  organizer: "https://organizer.example",
  participant: "https://participant.example",
};
// Scores and the clock of an event go on without a request.
const PAUSE_MS = 2_000;

let host;
let key;
let attending;
/** Does what is waiting, one after the other. */
const attend = () => {
  attending ??= host.attend().catch(report);
  return attending.finally(() => {
    attending = undefined;
  });
};

const encoder = new TextEncoder();
// Keep the organizer, participant and cloud sessions separate.
const jars = {};
async function ask({ screen, method = "GET", target, headers = [], body = "" }) {
  jars[screen] ??= new Map();
  const jar = jars[screen];
  const origin = ORIGINS[screen];
  const own = new Map();
  for (let at = 0; at < headers.length; at += 2)
    own.set(headers[at].toLowerCase(), headers[at + 1]);
  if (origin) own.set("host", new URL(origin).host);
  if (jar.size) own.set("cookie", [...jar].map((pair) => pair.join("=")).join("; "));
  const exchange = {
    method,
    target,
    headers: [...own].flat(),
    remote: "visitor",
    body: async () => encoder.encode(body),
  };
  const answer = origin
    ? await host.answer(screen === "organizer", exchange)
    : await host.visit(exchange);
  const { status, headers: told, text = "", waiting } = answer;
  answer.free();
  const kept = [];
  for (let at = 0; at < told.length; at += 2) {
    if (told[at].toLowerCase() !== "set-cookie") kept.push(told[at], told[at + 1]);
    else {
      const [pair, ...rest] = told[at + 1].split("; ");
      const name = pair.slice(0, pair.indexOf("="));
      if (rest.includes("Max-Age=0")) jar.delete(name);
      else jar.set(name, pair.slice(name.length + 1));
    }
  }
  if (waiting) attend();
  return { status, headers: kept, text };
}

/** The JSON that the API answers. */
async function call(screen, token, method, path, body) {
  const headers = ["content-type", "application/json"];
  if (token) headers.push("authorization", `Bearer ${token}`);
  const target = `/api/${path}`;
  const given = { screen, method, target, headers, body: body && JSON.stringify(body) };
  const { status, text } = await ask(given);
  const value = text ? JSON.parse(text) : {};
  if (status >= 400) throw new Error(`${path}: ${value.message ?? status}`);
  return value;
}

const signIn = () => call("organizer", "", "POST", "host/login", { key });

/** Fetches the compiled host and says how far it is. */
async function download() {
  const answer = await fetch(new URL("./service_bg.wasm", import.meta.url));
  if (!answer.ok) throw new Error(`service_bg.wasm (HTTP ${answer.status})`);
  let received = 0;
  const count = new TransformStream({
    transform(part, controller) {
      received += part.length;
      self.postMessage({ received });
      controller.enqueue(part);
    },
  });
  const headers = { "content-type": "application/wasm" };
  return new Response(answer.body.pipeThrough(count), { headers });
}

const acts = {
  async open({ language, preview = false, problemId = null }) {
    const [module, catalog] = await Promise.all([
      download(),
      fetch(new URL("./catalog.txt", import.meta.url)).then((answer) => answer.text()),
    ]);
    await load({ module_or_path: module });
    host = await openHost(port, catalog, preview);
    key = await host.organizerKey();
    const organizer = await signIn();
    const { stacks, battles } = JSON.parse(catalog);
    const problems = [...stacks, ...battles];
    let participant = null;
    // A direct link in a preview follows the same public-page path and still
    // prepares the entire catalog in one competition.
    if (preview && problemId === null) await register(call, organizer);
    else participant = await prepare({ attend, call, language }, organizer, problems);
    const view =
      participant && problemId !== null
        ? await call("participant", participant.token, "GET", "portal/me")
        : { problems: [] };
    const destination = initialPlace(problemId, view.problems);
    setInterval(attend, PAUSE_MS);
    return { organizer, participant, ...destination };
  },
  enter: signIn,
  ask,
};

self.addEventListener("message", async ({ data: { id, act, given } }) => {
  try {
    self.postMessage({ id, value: await acts[act](given) });
  } catch (error) {
    self.postMessage({ id, error: error.message });
  }
});
