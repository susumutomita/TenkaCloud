export const functionName = "keep-it-cold-controller";
const functions = "/2015-03-31/functions";
const configuration = `${functions}/${functionName}/configuration`;
const source = `/_simulator/v1/lambda/${functionName}/source`;
const maxBodyBytes = 16 * 1024;

// A console operation is data for an isolated guest, never a URL or request to forward.
export function consoleOperation(path, { method = "GET", body } = {}) {
  if (method === "GET" && body === undefined) {
    if (path === functions) return { kind: "list" };
    if (path === configuration) return { kind: "configuration" };
    if (path === source) return { kind: "source" };
    if (path === "/practice/recovery-snapshot") return { kind: "recovery-snapshot" };
    if (path === "/practice/defense-readback") return { kind: "defense-readback" };
  }
  if (method === "PUT" && path === source) return sourceReplacement(body);
  throw new TypeError("この操作は冷蔵庫の実践モードでは利用できません。");
}

function sourceReplacement(body) {
  if (typeof body !== "string" || new TextEncoder().encode(body).length > maxBodyBytes) {
    throw new TypeError("ソースの更新形式またはサイズが正しくありません。");
  }
  const data = JSON.parse(body);
  if (
    !data ||
    Object.keys(data).length !== 2 ||
    typeof data.Source !== "string" ||
    typeof data.RevisionId !== "string" ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(data.RevisionId)
  ) {
    throw new TypeError("ソースと現在のリビジョンを指定してください。");
  }
  return { kind: "replace-source", revision: data.RevisionId, source: data.Source };
}
