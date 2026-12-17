const root = "/2015-03-31/functions";
const sourceRoot = "/_simulator/v1/lambda/";
const name = "keep-it-cold-controller";
const sourcePath = sourceRoot + name + "/source";
const reads = new Map([
  [root, "lambda-list"],
  [root + "/" + name + "/configuration", "lambda-configuration"],
  [sourcePath, "lambda-source"],
]);
const repairHash = "77161830c923fa2dc4824ecb347926bab4bdf6332bfdf5eeb4681a58ad02d5c5";
const allowedHeaders = new Set(["content-type", "x-simulator-region", "x-simulator-service", "x-simulator-principal"]);

// The pinned stock inline editor sends JSON.stringify({Source, RevisionId}).
// Check the user's actual edit before reducing it to a revision-only command.
// The guest constructs and verifies the same repair independently.
async function repairRevision(body) {
  if (typeof body !== "string" || body.length > 16384) return null;
  let edit;
  try {
    edit = JSON.parse(body);
  } catch {
    return null;
  }
  if (typeof edit?.Source !== "string" || typeof edit.RevisionId !== "string"
      || !/^[0-9a-f]{32}$/.test(edit.RevisionId) || Object.keys(edit).length !== 2
      || JSON.stringify(edit) !== body) return null;

  const source = edit.Source.replaceAll("\r\n", "\n");
  let end = source.length;
  while (end > 0 && source[end - 1] === "\n") end--;
  const bytes = new TextEncoder().encode(source.slice(0, end) + "\n");
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const hash = Array.from(digest, byte => byte.toString(16).padStart(2, "0")).join("");
  return hash === repairHash ? edit.RevisionId : null;
}

export function createArm64LambdaRequest(session, { signal, lang = "en" } = {}) {
  const failure = (status, ja, en) => Response.json({ message: lang === "ja" ? ja : en }, { status });
  const refused = () => failure(403, "この演習では対象の関数を開いてコードを編集できます。", "Open the exercise function and edit its code inline.");
  return async (path, options = {}) => {
    if (typeof path !== "string" || (!path.startsWith(root) && !path.startsWith(sourceRoot))) return null;
    const check = () => {
      signal?.throwIfAborted();
      options.signal?.throwIfAborted();
    };
    check();
    const headers = new Headers(options.headers);
    if ([...headers.keys()].some(key => !allowedHeaders.has(key))
        || headers.get("Content-Type") !== "application/json"
        || (headers.has("X-Simulator-Principal") && headers.get("X-Simulator-Principal") !== "fridge-participant")
        || headers.get("X-Simulator-Service") !== (path === sourcePath ? null : "lambda")) return refused();
    if (headers.get("X-Simulator-Region") !== "us-east-1") {
      return failure(400, "リージョンを us-east-1 に切り替えてください。", "Switch the Region to us-east-1.");
    }
    const method = options.method ?? "GET";
    let action = reads.get(path), revision = "";
    if (method === "PUT" && path === sourcePath) {
      revision = await repairRevision(options.body);
      check();
      if (!revision) {
        return failure(400, "在庫検索のコメントで指定された1行だけ、行頭の # とその後の空白を外してください。",
          "Uncomment only the indicated inventory query line, removing the # and the space after it.");
      }
      action = "lambda-repair";
    } else if (!action || method !== "GET" || options.body != null) {
      return refused();
    }
    const result = await session.lambda(action, revision);
    check();
    switch (result?.status) {
      case 200: return Response.json(result.data);
      case 401: return failure(401, "再度サインインしてください。", "Sign in again.");
      case 403: return refused();
      case 404: return failure(404, "対象の関数が見つかりません。", "The exercise function was not found.");
      case 412: return failure(412, "関数が更新されました。画面を開き直してください。", "Function revision changed. Reopen the console.");
      default: return failure(502, "関数の保存状態を確認できません。", "Could not verify the saved function.");
    }
  };
}
