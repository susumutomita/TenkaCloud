// The thread of the host, so that the page around it never waits.

import { port, report } from "./platform.js";
import { enter, prepare } from "./players.js";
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
// Each visitor of the simulated AWS has a session of their own.
const jars = {};
async function ask({ screen, visitor = screen, method = "GET", target, headers = [], body = "" }) {
  jars[visitor] ??= new Map();
  const jar = jars[visitor];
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
  if (!answer.ok) throw new Error(`The host is missing: ${answer.status}.`);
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
  async open({ choice, language }) {
    const [module, catalog] = await Promise.all([
      download(),
      fetch(new URL("./catalog.txt", import.meta.url)).then((answer) => answer.text()),
    ]);
    await load({ module_or_path: module });
    host = await openHost(port, catalog);
    key = await host.organizerKey();
    const world = { ask, attend, call, language };
    const organizer = await signIn();
    const opened = await prepare(world, organizer, choice);
    setInterval(attend, PAUSE_MS);
    enter(world, opened.others).catch(report);
    return { organizer, participant: opened.participant };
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
