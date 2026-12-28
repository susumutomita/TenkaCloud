// Runs the compiled rules by a script: time stands still between two requests, and chance is a
// sequence that `parity.rs` knows as well.
import catalog from "./catalog.txt";
import { Exchange, port } from "./platform.js";
import { initSync, Service } from "./service.js";
import rules from "./service_bg.wasm";

let now = 0;
let drawn = 0;
let log = [];
const scripted = {
  ...port,
  now: () => now,
  random: (length) =>
    Uint8Array.from({ length }, () => {
      drawn = (Math.imul(drawn, 1_664_525) + 1_013_904_223) >>> 0;
      return drawn >>> 24;
    }),
  log: (message) => log.push(message),
  // Only the script moves the time. A short pause is how work waits for its turn to be stored.
  sleep: (milliseconds) =>
    milliseconds < 1_000 ? port.sleep(milliseconds) : new Promise(() => undefined),
};

let services;
function start(env) {
  initSync({ module: rules });
  const database = JSON.stringify({ url: env.DATABASE_URL, token: null });
  const service = (deployment) =>
    new Service(scripted, JSON.stringify(deployment), database, catalog);
  return { admin: service(env.ADMIN), participant: service(env.PARTICIPANT) };
}

export default {
  async fetch(request, env) {
    const call = await request.json();
    services ??= start(env);
    now = call.now;
    log = [];
    const service = services[call.role];
    if (call.organization) {
      await service.attend(call.organization, call.until);
      return Response.json({ log });
    }
    const { method, headers } = call;
    const body = method === "GET" ? undefined : call.body;
    const asked = new Request(new URL(call.target, "https://rules.invalid"), {
      method,
      headers,
      body,
    });
    const remote = asked.headers.get("cf-connecting-ip") ?? "";
    const answer = await service.answer(new Exchange(asked, remote));
    const { status, text, file, guessed, waiting } = answer;
    const known = { status, headers: answer.headers, text, file, guessed, waiting };
    return Response.json({ ...known, log });
  },
};
