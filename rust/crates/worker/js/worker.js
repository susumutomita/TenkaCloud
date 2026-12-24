// The platform's half of the service: everything that only JavaScript can reach in a Worker.
// `service.js` and `service_bg.wasm` are the compiled rules; `battles.js` and `catalog.txt` are
// written when the service is deployed, because a Worker cannot run code that it receives later.
import { WorkerEntrypoint } from "cloudflare:workers";
import battles from "./battles.js";
import catalog from "./catalog.txt";
import surroundings from "./engine.js";
import { __wbg_reset_state, compare, initSync, Service, sha256, stopped } from "./service.js";
import rules from "./service_bg.wasm";

// Accepted work begins at once in the request that caused it, for as long as that may last. After
// that, and after an isolate ended, the schedule finds it.
const FOLLOW_UP_MS = 25_000;
// The schedule runs every minute; one look ends before the next one begins.
const LOOK_MS = 50_000;

const report = (error) => console.error(error instanceof Error ? error.message : String(error));

class Incoming {
  #body;
  constructor(answer) {
    this.status = answer.status;
    this.headers = [...answer.headers].flat();
    this.#body = answer.body?.getReader();
  }
  async next() {
    const part = await this.#body?.read();
    return part?.value;
  }
  cancel() {
    this.#body?.cancel().catch(report);
  }
}

let load;
const port = {
  now: () => Date.now(),
  random: (length) => crypto.getRandomValues(new Uint8Array(length)),
  log: (message) => console.log(message),
  sleep: (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)),
  async send(method, url, pairs, body) {
    const headers = new Headers();
    for (let index = 0; index < pairs.length; index += 2)
      if (pairs[index].toLowerCase() !== "host") headers.append(pairs[index], pairs[index + 1]);
    const content = method === "GET" ? undefined : body;
    return new Incoming(await fetch(url, { method, headers, body: content, redirect: "manual" }));
  },
  plugin(digest) {
    if (!Object.hasOwn(battles, digest)) return undefined;
    load ??= surroundings({ sha256, compare });
    return load(battles[digest]);
  },
};

class Exchange {
  #request;
  constructor(request) {
    const url = new URL(request.url);
    this.#request = request;
    this.method = request.method;
    this.target = `${url.pathname}${url.search}`;
    this.headers = [...request.headers].flat();
    // Set by the platform itself, whatever a client sends.
    this.remote = request.headers.get("cf-connecting-ip") ?? "";
  }
  async body(limit) {
    if (Number(this.#request.headers.get("content-length") ?? 0) > limit) return undefined;
    const parts = [];
    let length = 0;
    for await (const part of this.#request.body ?? []) {
      length += part.length;
      if (length > limit) return undefined;
      parts.push(part);
    }
    const body = new Uint8Array(length);
    let offset = 0;
    for (const part of parts) {
      body.set(part, offset);
      offset += part.length;
    }
    return body;
  }
}

let service;
function running(env) {
  // A fault in the compiled rules leaves them in an unknown state. Everything they knew is stored.
  if (service && stopped()) {
    service = undefined;
    __wbg_reset_state();
  }
  if (!service) {
    initSync({ module: rules });
    const deployment = JSON.stringify({ ...env.DEPLOYMENT, masterKey: env.MASTER_KEY });
    const database = JSON.stringify({ url: env.DATABASE_URL, token: env.DATABASE_TOKEN ?? null });
    service = new Service(port, deployment, database, catalog);
  }
  return service;
}

const plain = (status, message) =>
  new Response(JSON.stringify({ error: "refused", kind: "refused", message }), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      "referrer-policy": "no-referrer",
    },
  });

async function respond(request, env, ctx) {
  const rulesOf = running(env);
  const exchange = new Exchange(request);
  const answer = await rulesOf.answer(exchange);
  // One isolate only counts its own; the platform counts for all of them.
  if (answer.guessed && env.GUESSES) {
    const { success } = await env.GUESSES.limit({ key: exchange.remote });
    if (!success) return plain(429, "Too many invalid credentials; retry in one minute.");
  }
  if (answer.waiting)
    ctx.waitUntil(rulesOf.attend(answer.waiting, Date.now() + FOLLOW_UP_MS).catch(report));
  const headers = new Headers();
  for (let index = 0; index < answer.headers.length; index += 2)
    headers.append(answer.headers[index], answer.headers[index + 1]);
  if (answer.file === undefined)
    return new Response(answer.text, { status: answer.status, headers });
  const file = await env.ASSETS.fetch(new URL(answer.file, "https://assets.invalid"));
  if (file.status !== 200) {
    await file.body?.cancel();
    return plain(404, "Asset not found.");
  }
  return new Response(file.body, { status: answer.status, headers });
}

/** Reached only through this Worker's own binding, so that each organization has its own limits. */
export class Attendant extends WorkerEntrypoint {
  attend(organization, until) {
    return running(this.env).attend(organization, until);
  }
}

export default {
  fetch(request, env, ctx) {
    const answered = respond(request, env, ctx);
    // What was accepted is also stored when whoever asked has gone.
    ctx.waitUntil(answered);
    return answered;
  },
  async scheduled(_controller, env) {
    const until = Date.now() + LOOK_MS;
    const waiting = await running(env).waiting();
    const looks = waiting.map((name) => env.ATTENDANT.attend(name, until).catch(report));
    await Promise.all(looks);
  },
};
