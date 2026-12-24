import { ARM64_PRACTICE_REGION } from "./arm64-console-logs-request.mjs";

const target = "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents";
const keys = new Set(["EventName", "EventSource", "ReadOnly", "Username", "EventId", "AccessKeyId"]);
const object = (value) => Boolean(value) && typeof value === "object" && !Array.isArray(value);

export function isTrailLookup(query) {
  return object(query) && Object.keys(query).length === 3
    && (query.key === "" ? query.value === "" : keys.has(query.key) && /^[ -~]{1,256}$/.test(query.value))
    && /^[A-Za-z0-9_.=-]{0,512}$/.test(query.token);
}

function lookupOf(headers, body) {
  if (headers.get("X-Amz-Target") !== target || headers.get("Content-Type") !== "application/x-amz-json-1.1"
      || typeof body !== "string" || body.length > 1024) return null;
  let input;
  try {
    input = JSON.parse(body);
  } catch {
    return null;
  }
  if (!object(input)) return null;
  const { LookupAttributes: attributes = [], NextToken: token = "", ...other } = input;
  if (Object.keys(other).length || !Array.isArray(attributes) || attributes.length > 1) return null;
  const [{ AttributeKey: key = "", AttributeValue: value = "", ...extra } = {}] = attributes;
  const query = { key, value, token };
  const complete = attributes.length === 0 || (key !== "" && Object.keys(extra).length === 0);
  return complete && isTrailLookup(query) ? query : null;
}

// The stock event history page is reduced to one typed lookup. No URL, header
// or credential crosses to the guest, and no other CloudTrail call exists here.
export function createArm64TrailRequest(session, { signal, lang = "en" } = {}) {
  const refuse = (status, type, ja, en) =>
    Response.json({ __type: type, message: lang === "ja" ? ja : en }, { status });
  return async (path, options = {}) => {
    const headers = new Headers(options.headers);
    if (path !== "/" || options.method !== "POST" || headers.get("X-Simulator-Service") !== "cloudtrail") return null;
    const check = () => {
      signal?.throwIfAborted();
      options.signal?.throwIfAborted();
    };
    check();
    if (headers.get("X-Simulator-Region") !== ARM64_PRACTICE_REGION) {
      return refuse(400, "InvalidRegion", "リージョンを us-east-1 に切り替えてください。", "Switch the Region to us-east-1.");
    }
    const query = lookupOf(headers, options.body);
    if (!query) {
      return refuse(403, "AccessDeniedException", "この画面ではイベント履歴の検索だけができます。", "This view only looks up the event history.");
    }
    const result = await session.trail(query);
    check();
    switch (result?.status) {
      case 200: return Response.json(result.data);
      case 400: return refuse(400, "InvalidLookupAttributesException", "この条件では検索できません。属性値を確認してください。", "This lookup is not valid. Check the attribute value.");
      case 401:
      case 403: return refuse(result.status, "AccessDeniedException", "イベント履歴を読む権限がありません。", "You are not allowed to read the event history.");
      // A history that could not be read must never look like an empty one.
      default: return refuse(502, "ServiceUnavailable", "イベント履歴を取得できませんでした。もう一度お試しください。", "The event history could not be read. Try again.");
    }
  };
}
