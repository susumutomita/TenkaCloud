// What the platform calls. `service.js` and `service_bg.wasm` are the compiled rules; `battles.js`
// and `catalog.txt` are written when the service is deployed, because a Worker cannot run code
// that it receives later.
import { WorkerEntrypoint } from "cloudflare:workers";
import catalog from "./catalog.txt";
import { Exchange, port, report } from "./platform.js";
import { __wbg_reset_state, initSync, Service, stopped } from "./service.js";
import rules from "./service_bg.wasm";

// Accepted work begins at once in the request that caused it, for as long as that may last. After
// that, and after an isolate ended, the schedule finds it.
const FOLLOW_UP_MS = 25_000;
// The schedule runs every minute; one look ends before the next one begins.
const LOOK_MS = 50_000;

let service;
function running(env) {
  // A fault in the compiled rules leaves them in an unknown state. Everything they knew is stored.
  if (service && stopped()) {
    service = undefined;
    __wbg_reset_state();
  }
  if (!service) {
    initSync({ module: rules });
    const { aws, ...settings } = env.DEPLOYMENT;
    const deployment = JSON.stringify({
      ...settings,
      masterKey: env.MASTER_KEY,
      aws: aws && { ...aws, secretAccessKey: env.AWS_SECRET },
    });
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

/** Only this Worker itself calls it, once for each organization, so that each has its own limits. */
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
  async scheduled(_controller, env, ctx) {
    const until = Date.now() + LOOK_MS;
    const waiting = await running(env).waiting();
    const looks = waiting.map((name) => ctx.exports.Attendant.attend(name, until).catch(report));
    await Promise.all(looks);
  },
};
