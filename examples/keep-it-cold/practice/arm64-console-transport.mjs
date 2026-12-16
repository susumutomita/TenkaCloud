import { createArm64LogsRequest } from "./arm64-console-logs-request.mjs";

// Only verified, typed exercise operations are exposed. Browser paths,
// cookies, auth headers and SDK credentials never cross this boundary.
const authHeaders = { "X-Simulator-Authentication": "required" };

export function createArm64ConsoleTransport(session, { signal, lang = "en" } = {}) {
  const lifetime = new AbortController();
  const attemptSignal = signal ? AbortSignal.any([signal, lifetime.signal]) : lifetime.signal;
  const logs = createArm64LogsRequest(session, { signal: attemptSignal, lang });
  let closed;
  const check = (requestSignal) => {
    attemptSignal.throwIfAborted();
    requestSignal?.throwIfAborted();
  };
  const unauthenticated = () => new Response(null, { status: 401, headers: authHeaders });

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
        const active = await session.status();
        check(options.signal);
        if (!active) return unauthenticated();
        return Response.json({
          principal: "fridge-participant",
          services: { logs: { console: true } },
        }, { headers: authHeaders });
      }
      if (path === "/_simulator/logout" && method === "POST" && options.body == null) {
        const signedOut = await session.signOut();
        check(options.signal);
        return new Response(null, { status: signedOut ? 204 : 503, headers: authHeaders });
      }
      const active = await session.status();
      check(options.signal);
      if (!active) return unauthenticated();
      return logs(path, options);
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
