import { createArm64LambdaRequest } from "./arm64-console-lambda-request.mjs";
import { iamAction } from "./arm64-console-iam-request.mjs";
import { createArm64LogsRequest } from "./arm64-console-logs-request.mjs";
import { createArm64TrailRequest } from "./arm64-console-trail-request.mjs";

// Only verified, typed exercise operations are exposed. Browser paths,
// cookies, auth headers and SDK credentials never cross this boundary.
const bucket = "/tc-keep-it-cold-defense-browser-retained";
const blockPath = bucket + "?publicAccessBlock";
const flags = ["BlockPublicAcls", "IgnorePublicAcls", "BlockPublicPolicy", "RestrictPublicBuckets"];
const reads = new Map([
  ["/", "storage-list"],
  [bucket + "?list-type=2&max-keys=1000", "storage-objects"],
  [blockPath, "storage-block-read"],
  [bucket + "/incident-report.txt", "storage-incident-note"],
]);

function storageAction(path, method, { body, headers }) {
  if (method === "GET" && body == null) return reads.get(path);
  if (method !== "PUT" || path !== blockPath) return undefined;
  const xml = typeof body === "string" && body.length < 512
    && new Headers(headers).get("Content-Type") === "application/xml"
    && /^<PublicAccessBlockConfiguration>([^]*)<\/PublicAccessBlockConfiguration>$/.exec(body);
  if (!xml) return undefined;
  const tags = new Set();
  let remaining = xml[1];
  while (remaining) {
    const field = /^<([A-Za-z]+)>true<\/\1>/.exec(remaining);
    if (!field || !flags.includes(field[1]) || tags.has(field[1])) return undefined;
    tags.add(field[1]);
    remaining = remaining.slice(field[0].length);
  }
  return tags.size === flags.length ? "storage-block-enable" : undefined;
}

const authHeaders = { "X-Simulator-Authentication": "required" };

export function createArm64ConsoleTransport(session, { signal, lang = "en" } = {}) {
  const lifetime = new AbortController();
  const attemptSignal = signal ? AbortSignal.any([signal, lifetime.signal]) : lifetime.signal;
  const logs = createArm64LogsRequest(session, { signal: attemptSignal, lang });
  const lambda = session.lambda ? createArm64LambdaRequest(session, { signal: attemptSignal, lang }) : null;
  const trail = session.trail ? createArm64TrailRequest(session, { signal: attemptSignal, lang }) : null;
  let closed;
  const check = (requestSignal) => {
    attemptSignal.throwIfAborted();
    requestSignal?.throwIfAborted();
  };
  const unauthenticated = () => new Response(null, { status: 401, headers: authHeaders });

  async function capabilities(options) {
    const active = await session.status();
    check(options.signal);
    if (!active) return unauthenticated();
    return Response.json({
      principal: "fridge-participant",
      services: {
        logs: { console: true },
        ...(session.storage ? { s3: { console: true } } : {}),
        ...(session.iam ? { iam: { console: true, accessKeyMetadata: true } } : {}),
        ...(lambda ? { lambda: { console: true } } : {}),
        ...(trail ? { cloudtrail: { eventHistory: true } } : {}),
      },
    }, { headers: authHeaders });
  }

  async function signOut(options) {
    const signedOut = await session.signOut();
    check(options.signal);
    return new Response(null, { status: signedOut ? 204 : 503, headers: authHeaders });
  }

  function denyIAM() {
    const message = lang === "ja"
      ? "この演習で確認された対象キーだけを無効化できます。"
      : "Only the access key identified in the incident note may be deactivated.";
    return new Response("<Error><Code>AccessDenied</Code><Message>" + message + "</Message></Error>",
      { status: 403, headers: { "Content-Type": "application/xml" } });
  }

  async function requestIAM(action, options) {
    if (!action || !session.iam) return denyIAM();
    const result = await session.iam(action);
    check(options.signal);
    if (!result) return new Response(null, { status: 502 });
    if (result.status === 403) return denyIAM();
    return new Response(result.xml, { status: result.status, headers: { "Content-Type": "application/xml" } });
  }

  async function requestStorage(action, options) {
    const result = await session.storage(action);
    check(options.signal);
    if (!result) return new Response(null, { status: 502 });
    return new Response(result.status === 204 ? null : result.body, {
      status: result.status,
      headers: { "Content-Type": action === "storage-incident-note" && result.status === 200
        ? "text/plain; charset=utf-8" : "application/xml" },
    });
  }

  async function requestService(path, method, options) {
    if (lambda) {
      const reply = await lambda(path, options);
      check(options.signal);
      if (reply) return reply;
    }
    if (trail) {
      const reply = await trail(path, options);
      check(options.signal);
      if (reply) return reply;
    }
    const iam = iamAction(path, options);
    if (iam !== undefined) return requestIAM(iam, options);
    const storage = storageAction(path, method, options);
    if (storage && session.storage) return requestStorage(storage, options);
    if (path === blockPath && method === "PUT") {
      return new Response(lang === "ja" ? "パブリックアクセスのブロックをすべて有効にしてください。" : "Enable all public access blocks.", { status: 400 });
    }
    return logs(path, options);
  }

  return Object.freeze({
    async open() {
      check();
      const opened = await session.open();
      check();
      return opened;
    },
    async request(path, options = {}) {
      const method = options.method ?? "GET";
      check(options.signal);
      if (path === "/_simulator/v1/capabilities" && method === "GET" && options.body == null) {
        return capabilities(options);
      }
      if (path === "/_simulator/logout" && method === "POST" && options.body == null) {
        return signOut(options);
      }
      const active = await session.status();
      check(options.signal);
      if (!active) return unauthenticated();
      return requestService(path, method, options);
    },
    close() {
      if (!closed) {
        closed = Promise.resolve().then(() => session.close());
        lifetime.abort();
      }
      return closed;
    },
  });
}
