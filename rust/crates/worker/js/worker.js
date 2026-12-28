// What the platform calls. `service.js` and `service_bg.wasm` are the compiled rules; `battles.js`
// and `catalog.txt` are written when the service is deployed, because a Worker cannot run code
// that it receives later.
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";
import catalog from "./catalog.txt";
import { bound, Exchange, port, report } from "./platform.js";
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
    const address = { url: env.DATABASE_URL, token: env.DATABASE_TOKEN ?? null };
    service = env.DB
      ? new Service(bound(env.DB), deployment, undefined, catalog)
      : new Service(port, deployment, JSON.stringify(address), catalog);
  }
  return service;
}

/** Plain values, because they can go to another process. */
async function answer(env, request, remote) {
  const answered = await running(env).answer(new Exchange(request, remote));
  const { status, headers, text, file, guessed, waiting } = answered;
  return { status, headers, text, file, guessed, waiting };
}

/**
 * With D1, all of the work happens in this one object, which stays in memory while people use the
 * service. The Worker's own processes come and go, and each of them would first have to start the
 * rules and read all that is stored. That takes longer than Cloudflare's free plan allows a request.
 */
export class Host extends DurableObject {
  answer(request, remote) {
    return answer(this.env, request, remote);
  }
  waiting() {
    return running(this.env).waiting();
  }
  attend(organization, until) {
    return running(this.env).attend(organization, until);
  }
}

/** Only this Worker itself calls it, once for each organization, so that each has its own limits. */
export class Attendant extends WorkerEntrypoint {
  attend(organization, until) {
    return running(this.env).attend(organization, until);
  }
}

// It is near the database, wherever somebody asks for it first.
const hostOf = (env) =>
  env.HOST
    ? env.HOST.getByName("host", { locationHint: env.LOCATION })
    : {
        answer: (request, remote) => answer(env, request, remote),
        waiting: () => running(env).waiting(),
        attend: (organization, until) => running(env).attend(organization, until),
      };

const plain = (status, kind, message) =>
  new Response(JSON.stringify({ error: kind, kind, message }), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      "referrer-policy": "no-referrer",
    },
  });

async function respond(request, env, ctx) {
  const host = hostOf(env);
  // Set by the platform itself, whatever a client sends.
  const remote = request.headers.get("cf-connecting-ip") ?? "";
  let answered;
  try {
    answered = await host.answer(request, remote);
  } catch (error) {
    // The process ended in the middle of it, as it does when the service is deployed again.
    report(error);
    const message = "The service was interrupted. Review the current state before you repeat this.";
    return plain(503, "outcome_unknown", message);
  }
  // One process only counts its own; the platform counts for all of them.
  if (answered.guessed && env.GUESSES) {
    const { success } = await env.GUESSES.limit({ key: remote });
    if (!success)
      return plain(429, "refused", "Too many invalid credentials; retry in one minute.");
  }
  if (answered.waiting)
    ctx.waitUntil(host.attend(answered.waiting, Date.now() + FOLLOW_UP_MS).catch(report));
  const headers = new Headers();
  for (let index = 0; index < answered.headers.length; index += 2)
    headers.append(answered.headers[index], answered.headers[index + 1]);
  if (answered.file === undefined)
    return new Response(answered.text, { status: answered.status, headers });
  const file = await env.ASSETS.fetch(new URL(answered.file, "https://assets.invalid"));
  if (file.status !== 200) {
    await file.body?.cancel();
    return plain(404, "refused", "Asset not found.");
  }
  return new Response(file.body, { status: answered.status, headers });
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
    const host = hostOf(env);
    const attendant = env.HOST ? host : ctx.exports.Attendant;
    const waiting = await host.waiting();
    const looks = waiting.map((name) => attendant.attend(name, until).catch(report));
    await Promise.all(looks);
  },
};
