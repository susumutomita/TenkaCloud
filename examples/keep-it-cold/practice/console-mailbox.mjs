import { consoleOperation } from "./console-contract.mjs";

const maxResponse = 128 * 1024;
const maxRequests = 256;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Only the fixed VM filesystem is touched; console input is never sent to the shell.
export function consoleRequest(fs, { wait = pause, now = Date.now } = {}) {
  let sequence = 0;
  let inFlight = false;
  let restartRequired = false;
  return async function request(path, options = {}) {
    const op = consoleOperation(path, options);
    options.signal?.throwIfAborted();
    if (restartRequired || sequence >= maxRequests) throw new Error("実践環境を再起動してください。");
    if (inFlight) throw new Error("前の操作が終わるまでお待ちください。");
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
          const { status, body } = parseReply(bytes);
          received = true;
          if (status >= 400) throw new Error(`演習コンソールの操作を完了できませんでした（${status}）。`);
          return new Response(JSON.stringify(body), {
            status,
            headers: { "Content-Type": "application/json" },
          });
        }
        await wait(150);
      }
      throw new Error("演習コンソールが応答しませんでした。");
    } finally {
      // Do not reuse an uncertain mailbox or dispatch concurrently after timeout/abort.
      restartRequired = !received;
      inFlight = false;
    }
  };
}

async function pendingReply(fs, id) {
  try {
    return await fs.read_file(`/console-reply-${id}.json`);
  } catch (error) {
    if (error?.name !== "FileNotFoundError" && error?.message !== "File not found") throw error;
    return null;
  }
}

function parseReply(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length > maxResponse) throw new Error("応答が不正です。");
  const value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  if (!value || !Number.isInteger(value.status) || value.status < 200 || value.status > 599) {
    throw new Error("応答が不正です。");
  }
  return value;
}
