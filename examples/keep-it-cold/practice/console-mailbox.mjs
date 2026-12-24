import { consoleOperation, notDeployedFormat } from "./console-contract.mjs";

const maxResponse = 128 * 1024;
const maxRequests = 256;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Only the fixed VM filesystem is touched; console input is never sent to the shell.
export function consoleRequest(fs, { wait = pause, now = Date.now, say = (ja) => ja } = {}) {
  let sequence = 0;
  let inFlight = false;
  let restartRequired = false;
  return async function request(path, options = {}) {
    const op = consoleOperation(path, options, say);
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
  if (kind === "replace-source" && status >= 400) throw new Error(deployFailure(status, say));
  if (status >= 400) throw new Error(say(`演習コンソールの操作を完了できませんでした（${status}）。`, `The practice console could not complete the operation (${status}).`));
  if (kind === "s3-read" || kind.startsWith("iam-")) {
    if (typeof body !== "string") throw new Error(say("コンソールの応答が不正です。", "Invalid console response."));
    return new Response(body, { status, headers: { "Content-Type": "application/xml" } });
  }
  return new Response(status === 204 ? null : JSON.stringify(body), {
    status, headers: { "Content-Type": "application/json" },
  });
}

// Say whether the code was saved. What the saved code does is a separate
// question, answered by the Test tab and the recovery check.
function deployFailure(status, say) {
  if (status === 400 || status === 413) return notDeployedFormat(say);
  if (status === 409 || status === 412) return say(
    "デプロイされませんでした。この関数を開いた後に、新しいリビジョンが保存されています。関数を開き直してから編集してください。",
    "Not deployed. A newer revision was saved after you opened this function. Reopen it before you edit.",
  );
  return say(
    `デプロイできたか確認できませんでした（${status}）。関数を開き直し、保存されているコードを確かめてください。`,
    `Could not confirm the deployment (${status}). Reopen the function and check the saved code.`,
  );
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
export function withPracticeInvocation(request, run, functionName, say = (ja) => ja) {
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
      proof = await run(snapshot, [{ event }]);
    } catch {
      // The code never ran, so this is not a function error.
      signal?.throwIfAborted();
      throw new Error(say(
        "演習用のPythonを起動できず、関数を実行できませんでした。もう一度テストしてください。",
        "The practice Python runtime did not start, so the function did not run. Test it again.",
      ));
    }
    signal?.throwIfAborted();
    const current = await read(signal);
    if (snapshot.RevisionId !== current.RevisionId || proof.revision !== current.RevisionId ||
        snapshot.Setpoint !== current.Setpoint || snapshot.Mode !== current.Mode) {
      throw new Error(say(
        "テスト中にコードまたは設定が変更されました。もう一度テストしてください。",
        "The deployed code or its settings changed. Run the test again.",
      ));
    }
    return invocationResponse(proof.results[0], headers);
  };
}

function invocationResponse({ outcome, error, log = "" }, requestHeaders) {
  const headers = new Headers({ "Content-Type": "application/json" });
  if (error) headers.set("X-Amz-Function-Error", "Unhandled");
  // Only what this invocation printed. The isolated runner writes no history.
  if (requestHeaders.get("X-Amz-Log-Type") === "Tail") {
    const tail = new TextEncoder().encode(log).slice(-4096);
    headers.set("X-Amz-Log-Result", btoa(String.fromCharCode(...tail)));
  }
  const body = error ? { errorMessage: error.message, errorType: error.type } : outcome;
  return new Response(JSON.stringify(body), { headers });
}
