import { isIAMAction } from "./arm64-console-iam-request.mjs";
import { isTrailLookup } from "./arm64-console-trail-request.mjs";

function decodeConsoleReply(packet, dataKey) {
  const value = JSON.parse(packet);
  if (!value || typeof value !== "object" || Array.isArray(value) || typeof value.ok !== "boolean") {
    throw new Error("Invalid console session reply");
  }
  if (!dataKey || !value.ok) {
    if (Object.keys(value).length !== 1) throw new Error("Invalid console session reply");
    return dataKey ? null : value.ok;
  }
  switch (dataKey) {
    case "storage": return decodeStorageReply(value);
    case "iam": return decodeIAMReply(value);
    case "lambda": return decodeLambdaReply(value);
    case "trail": return decodeTrailReply(value);
    default: return decodeLogsReply(value, dataKey);
  }
}

function hasScopedReply(value, result) {
  return Object.keys(value).length === 2 && Boolean(result) && Object.keys(result).length === 2;
}

function decodeStorageReply(value) {
  const result = value.storage;
  if (!hasScopedReply(value, result) || ![200, 204, 403, 404].includes(result.status)
      || typeof result.body !== "string"
      || (result.status === 204 ? result.body !== "" : result.body.length === 0)) {
    throw new Error("Invalid console storage response");
  }
  return result;
}

function decodeIAMReply(value) {
  const result = value.iam;
  if (!hasScopedReply(value, result) || ![200, 403].includes(result.status)
      || typeof result.xml !== "string" || !result.xml) {
    throw new Error("Invalid console IAM response");
  }
  return result;
}

function decodeLambdaReply(value) {
  const result = value.lambda;
  if (!hasScopedReply(value, result) || ![200, 401, 403, 404, 412, 502].includes(result.status)
      || !result.data || typeof result.data !== "object" || Array.isArray(result.data)) {
    throw new Error("Invalid console Lambda response");
  }
  return result;
}

function decodeTrailReply(value) {
  const result = value.trail;
  if (!hasScopedReply(value, result) || ![200, 400, 401, 403].includes(result.status)
      || !result.data || (result.status === 200 && !Array.isArray(result.data.Events))) {
    throw new Error("Invalid console event history response");
  }
  return result;
}

function decodeLogsReply(value, logKey) {
  if (Object.keys(value).length !== 2 || !value.logs || !Array.isArray(value.logs[logKey])) {
    throw new Error("Invalid console log response");
  }
  if (Object.keys(value.logs).length !== 1) throw new Error("Invalid console log response");
  return value.logs;
}

// This is a private unkernel pipe, not a browser cookie store or network
// proxy. The guest's native login accepts or rejects the participant. Only
// auth results and scoped log data come back. Never a Cookie or token.
export function bindArm64ConsoleSession(process, { signal } = {}) {
  signal?.throwIfAborted();
  const input = process.stdin.getWriter();
  const output = process.stdout.getReader();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let waiting = Promise.resolve();
  let partial = "";
  let closed;
  const onAbort = () => { close().catch(() => undefined); };
  signal?.addEventListener("abort", onAbort, { once: true });
  process.stderr.cancel().catch(() => undefined);

  function close() {
    if (!closed) {
      signal?.removeEventListener("abort", onAbort);
      closed = Promise.allSettled([output.cancel(), input.abort()]).then(() => undefined);
    }
    return closed;
  }

  async function readReply(logs) {
    const max = logs ? 256 * 1024 : 128;
    for (;;) {
      const newline = partial.indexOf("\n");
      if (newline !== -1) {
        if (newline > max) throw new Error("Invalid console session reply");
        const packet = partial.slice(0, newline);
        partial = partial.slice(newline + 1);
        return decodeConsoleReply(packet, logs);
      }
      const { value, done } = await output.read();
      if (done) throw new Error("Console session ended");
      partial += decoder.decode(value, { stream: true });
      if (partial.length > max) throw new Error("Invalid console session reply");
    }
  }

  function request(action, logs, fields = {}) {
    const task = waiting.then(async () => {
      signal?.throwIfAborted();
      if (closed) throw new Error("Console session ended");
      try {
        await input.write(encoder.encode(JSON.stringify({ action, ...fields }) + "\n"));
        return await readReply(logs);
      } catch {
        await close();
        throw new Error("Could not verify the participant console session");
      }
    });
    waiting = task.catch(() => undefined);
    return task;
  }

  return {
    open: () => request("open"),
    status: () => request("status"),
    signOut: () => request("sign-out"),
    readLogs(kind) {
      const key = { "log-groups": "logGroups", "log-streams": "logStreams", "log-app": "events", "log-changes": "events" };
      if (!Object.hasOwn(key, kind)) return Promise.reject(new TypeError("Unknown console log read"));
      return request(kind, key[kind]);
    },
    storage(action) {
      if (!["storage-list", "storage-objects", "storage-incident-note", "storage-block-read", "storage-block-enable"].includes(action)) {
        return Promise.reject(new TypeError("Unknown console storage operation"));
      }
      return request(action, "storage");
    },
    iam(action) {
      if (!isIAMAction(action)) return Promise.reject(new TypeError("Unknown console IAM operation"));
      return request(action, "iam");
    },
    lambda(action, revision = "") {
      if (!["lambda-list", "lambda-configuration", "lambda-source", "lambda-repair"].includes(action)
          || (action === "lambda-repair" ? typeof revision !== "string" || !/^[a-f0-9]{32}$/.test(revision) : revision !== "")) {
        return Promise.reject(new TypeError("Unknown console Lambda operation"));
      }
      return request(action, "lambda", revision ? { revision } : {});
    },
    trail(lookup) {
      if (!isTrailLookup(lookup)) return Promise.reject(new TypeError("Unknown console event lookup"));
      return request("trail-events", "trail", { lookup });
    },
    close,
  };
}

// Tells the game what the player has read or saved in the console, by kind, so
// that guidance can move on. It never says whether a change was right.
export function watchArm64ConsoleSession(session, onActivity) {
  const watched = (name, activityOf) => async (action, ...rest) => {
    const reply = await session[name](action, ...rest);
    const activity = reply && (reply.status ?? 200) < 400 ? activityOf(action) : undefined;
    if (activity) onActivity(activity);
    return reply;
  };
  return {
    ...session,
    readLogs: watched("readLogs", (action) => action === "log-app" ? "logs-read" : undefined),
    trail: watched("trail", () => "trail-read"),
    storage: watched("storage", (action) => action === "storage-block-enable" ? "storage-saved" : undefined),
    iam: watched("iam", (action) => action.startsWith("iam-deactivate:") ? "key-saved" : undefined),
  };
}
