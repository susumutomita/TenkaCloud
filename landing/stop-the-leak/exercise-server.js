// The server of this one exercise: two fictional members, their records and one read rule.
// It mirrors challenges/stackstack-defend/intro/worker.mjs of TenkaCloudChallenge, with a
// function call in place of loopback HTTP. The rule evaluator is the pinned original file.
import { decide, validatePolicy } from "./access-policy.mjs?v=475120e2be";

export const SCOPES = ["all", "owner", "deny", "off", "throttle", "observed"];

const ACTORS = [
  { id: "a", role: "member" },
  { id: "b", role: "member" },
];
const PEOPLE = {
  ja: { a: "架空 太郎", b: "架空 花子", address: "架空県サンプル市1-2-3（実在しません）" },
  en: {
    a: "Alex Example",
    b: "Sam Example",
    address: "123 Example Street, Sampletown (does not exist)",
  },
  es: {
    a: "Ana Ejemplo",
    b: "Luis Ejemplo",
    address: "Calle Ejemplo 123, Ciudad Muestra (no existe)",
  },
};

function newId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function policyFor(scope, ids = []) {
  const allowed = { owner: [{ ownerIs: "actor" }], deny: [], observed: ids.map((id) => ({ id })) };
  return {
    enabled: scope !== "off",
    readsPerRound: scope === "throttle" ? 1 : 200,
    rules: (allowed[scope] ?? ["*"]).map((resource) => ({
      effect: "allow",
      actions: ["read"],
      actor: "*",
      resource,
    })),
  };
}

/** Accept exactly one known value under one known key, as the original gateway does. */
function oneOf(body, key, values) {
  if (Object.keys(body).join() !== key || !values.includes(body[key]))
    throw new Error("invalid operation");
  return body[key];
}

export function createExerciseServer(locale = "ja") {
  const people = PEOPLE[locale] ?? PEOPLE.ja;
  const makeRecord = (ownerId) => ({
    id: newId(),
    ownerId,
    name: people[ownerId],
    address: people.address,
    contact: `${ownerId}@example.invalid`,
  });
  const records = ACTORS.map((actor) => makeRecord(actor.id));
  let scope = "all";
  let policy = policyFor(scope);
  let sawOwn = false;
  let sawLeak = false;
  let passed = false;

  function statusFor(actor, record) {
    if (!record) return 404;
    if (!policy.enabled) return 503;
    if (policy.readsPerRound < 2) return 429;
    return decide(policy, actor, "read", record) ? 200 : 403;
  }
  // Every read, including the ones made to check the fix, gets a serialized body from here.
  function read(actor, id) {
    const record = records.find((item) => item.id === id);
    const status = statusFor(actor, record);
    const refusal = { error: status === 403 ? "forbidden" : "unavailable" };
    return { status, body: JSON.stringify(status === 200 ? record : refusal) };
  }

  const operations = {
    state: () => ({
      sawOwn,
      sawLeak,
      passed,
      scope,
      ids: records.slice(0, 2).map((record) => record.id),
    }),
    read(body) {
      const own = oneOf(body, "target", ["self", "other"]) === "self";
      const { id } = records[own ? 0 : 1];
      const answer = read(ACTORS[0], id);
      if (answer.status === 200) {
        if (own) sawOwn = true;
        else sawLeak = true;
      }
      return {
        request: `GET /profile?id=${id}`,
        status: answer.status,
        body: JSON.parse(answer.body),
      };
    },
    policy(body) {
      const chosen = oneOf(body, "scope", SCOPES);
      const checked = validatePolicy(
        policyFor(
          chosen,
          records.slice(0, 2).map((record) => record.id),
        ),
      );
      if (checked.errors.length) throw new Error("invalid policy");
      policy = checked.value;
      scope = chosen;
      passed = false;
      return { saved: true };
    },
    verify() {
      // New random records on every run, so a rule that lists the known IDs cannot pass.
      const fresh = ACTORS.map((actor) => makeRecord(actor.id));
      records.push(...fresh);
      try {
        const checks = ACTORS.flatMap((actor) =>
          records.map((record) => {
            const answer = read(actor, record.id);
            const own = actor.id === record.ownerId;
            return {
              actor: actor.id,
              owner: record.ownerId,
              fresh: fresh.includes(record),
              status: answer.status,
              ok: own
                ? answer.status === 200 && answer.body === JSON.stringify(record)
                : answer.status === 403,
            };
          }),
        );
        const observed = sawOwn && sawLeak;
        passed = observed && checks.every((check) => check.ok);
        return { passed, observed, checks };
      } finally {
        records.splice(ACTORS.length);
      }
    },
  };

  return {
    handle(op, body = {}) {
      if (!Object.hasOwn(operations, op)) throw new Error("invalid operation");
      return operations[op](body);
    },
  };
}
