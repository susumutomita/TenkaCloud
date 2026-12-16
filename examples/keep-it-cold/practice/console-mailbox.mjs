import { consoleOperation } from "./console-contract.mjs";

const maxResponse = 128 * 1024;
const maxRequests = 256;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Only the fixed VM filesystem is touched; console input is never sent to the shell.
export function consoleRequest(fs, { wait = pause, now = Date.now, say = (ja) => ja } = {}) {
  let sequence = 0;
  let inFlight = false;
  let restartRequired = false;
  return async function request(path, options = {}) {
    const op = consoleOperation(path, options);
    options.signal?.throwIfAborted();
    if (restartRequired || sequence >= maxRequests) throw new Error(say("実践環境を再起動してください。", "Restart the practice environment."));
    if (inFlight) throw new Error(say("前の操作が終わるまでお待ちください。", "Wait for the previous operation to finish."));
    inFlight = true;
    const id = ++sequence;
    let received = false;
    try {
      const start = now();
      await fs.create_file(`/console-request-${id}.json`, new TextEncoder().encode(JSON.stringify(op)));
      while (now() - start < 18_000) {
        options.signal?.throwIfAborted();
        const bytes = await pendingReply(fs, id);
        if (bytes) {
          const reply = parseReply(bytes, say);
          received = true;
          return operationResponse(op.kind, reply, say);
        }
        await wait(150);
      }
      throw new Error(say("演習コンソールが応答しませんでした。", "The practice console did not respond."));
    } finally {
      // Do not reuse an uncertain mailbox or dispatch concurrently after timeout/abort.
      restartRequired = !received;
      inFlight = false;
    }
  };
}

function operationResponse(kind, { status, body }, say) {
  if (kind === "s3-read" && status === 404 && body?.code === "NoSuchPublicAccessBlockConfiguration") {
    throw new Error("NoSuchPublicAccessBlockConfiguration: no configuration");
  }
  if (status >= 400) throw new Error(say(`演習コンソールの操作を完了できませんでした（${status}）。`, `The practice console could not complete the operation (${status}).`));
  if (kind === "s3-read" || kind.startsWith("iam-")) {
    if (typeof body !== "string") throw new Error(say("コンソールの応答が不正です。", "Invalid console response."));
    return new Response(body, { status, headers: { "Content-Type": "application/xml" } });
  }
  return new Response(status === 204 ? null : JSON.stringify(body), {
    status, headers: { "Content-Type": "application/json" },
  });
}

async function pendingReply(fs, id) {
  try {
    return await fs.read_file(`/console-reply-${id}.json`);
  } catch (error) {
    if (error?.name !== "FileNotFoundError" && error?.message !== "File not found") throw error;
    return null;
  }
}

function parseReply(bytes, say) {
  if (!(bytes instanceof Uint8Array) || bytes.length > maxResponse) throw new Error(say("応答が不正です。", "The console returned an invalid response."));
  const value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  if (!value || !Number.isInteger(value.status) || value.status < 200 || value.status > 599) {
    throw new Error(say("応答が不正です。", "The console returned an invalid response."));
  }
  return value;
}

// The Test tab invokes only the deployed training handler in the existing
// read-only Worker. It never sends the event to the shell or updates the game.
export function withPracticeInvocation(request, run, functionName) {
  const path = `/2015-03-31/functions/${functionName}/invocations`;
  const read = async (signal) =>
    (await request("/practice/recovery-snapshot", { signal })).json();

  return async (target, options = {}) => {
    if (target !== path || options.method !== "POST") return request(target, options);
    const { signal, body } = options;
    const headers = new Headers(options.headers);
    if (headers.get("X-Simulator-Service") !== "lambda" ||
        headers.get("X-Simulator-Region") !== "ap-northeast-1" ||
        headers.get("Content-Type") !== "application/json") throw new Error("Invalid Lambda scope.");
    if (typeof body !== "string" || new TextEncoder().encode(body).length > 4096) {
      throw new Error("Invalid training event size.");
    }
    const event = JSON.parse(body);
    signal?.throwIfAborted();
    const snapshot = await read(signal);
    signal?.throwIfAborted();
    let proof;
    try {
      proof = await run(snapshot, event);
    } catch {
      signal?.throwIfAborted();
      return invocationResponse({ errorMessage: "The training handler did not complete." }, headers, true);
    }
    signal?.throwIfAborted();
    const current = await read(signal);
    if (snapshot.RevisionId !== current.RevisionId || proof.revision !== current.RevisionId ||
        snapshot.Setpoint !== current.Setpoint || snapshot.Mode !== current.Mode) {
      throw new Error("The deployed code or its settings changed. Run the test again.");
    }
    return invocationResponse(proof.outcome, headers);
  };
}

function invocationResponse(body, requestHeaders, failed = false) {
  const headers = new Headers({ "Content-Type": "application/json" });
  if (failed) headers.set("X-Amz-Function-Error", "Unhandled");
  // The isolated runner does not expose process logs, and writes no history.
  if (requestHeaders.get("X-Amz-Log-Type") === "Tail") headers.set("X-Amz-Log-Result", "");
  return new Response(JSON.stringify(body), { headers });
}
