export const ARM64_PRACTICE_REGION = "us-east-1";
const group = "/tenkacloud/keep-it-cold";

function scopeOf(path, options) {
  if (path !== "/" || options.method !== "POST" || typeof options.body !== "string"
      || options.body.length > 512) return null;
  const headers = new Headers(options.headers);
  if (headers.get("X-Simulator-Region") !== ARM64_PRACTICE_REGION || headers.get("X-Simulator-Service") !== "logs"
      || headers.get("Content-Type") !== "application/x-amz-json-1.1") return null;

  let body;
  try {
    body = JSON.parse(options.body);
  } catch {
    return null;
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) return null;
  switch (headers.get("X-Amz-Target")) {
    case "Logs_20140328.DescribeLogGroups":
      return Object.keys(body).length === 1 && body.limit === 50 ? "log-groups" : null;
    case "Logs_20140328.DescribeLogStreams":
      return Object.keys(body).length === 2 && body.logGroupName === group && body.limit === 50
        ? "log-streams" : null;
    case "Logs_20140328.GetLogEvents":
      return eventAction(body);
    default:
      return null;
  }
}

function eventAction(body) {
  if (Object.keys(body).length !== 4 || body.logGroupName !== group
      || body.limit !== 100 || body.startFromHead !== true) return null;
  switch (body.logStreamName) {
    case "app.log": return "log-app";
    case "aws-changes.log": return "log-changes";
    case "cloudtrail-events.log": return "log-trail";
    default: return null;
  }
}

// The stock console's CloudWatch view can supply its ordinary request options.
// This adapter never forwards a URL, headers, body, or credentials to the VM;
// only an already-scoped read action can cross the private participant pipe.
export function createArm64LogsRequest(session, { signal, lang = "en" } = {}) {
  const message = (ja, en) => lang === "ja" ? ja : en;
  return async (path, options = {}) => {
    const checkAbort = () => {
      signal?.throwIfAborted();
      options.signal?.throwIfAborted();
    };
    checkAbort();
    const action = scopeOf(path, options);
    if (!action) throw new Error(message("この画面では演習ログの閲覧だけができます。", "This view only reads the exercise logs."));
    const page = await session.readLogs(action);
    checkAbort();
    if (!page) throw new Error(message("演習ログを取得できません。", "The exercise logs are unavailable."));
    return Response.json(page);
  };
}
