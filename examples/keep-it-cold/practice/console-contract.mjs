export const functionName = "keep-it-cold-controller";
export const practiceBucket = "tc-keep-it-cold-defense-browser-retained";
export const lookupEventsTarget = "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents";
const storagePath = `/${practiceBucket}?publicAccessBlock`;
const blockFlags = ["BlockPublicAcls", "IgnorePublicAcls", "BlockPublicPolicy", "RestrictPublicBuckets"];
const functions = "/2015-03-31/functions";
const configuration = `${functions}/${functionName}/configuration`;
const source = `/_simulator/v1/lambda/${functionName}/source`;
const maxSourceBytes = 16 * 1024;
// JSON may escape one source byte as six.
const maxBodyBytes = 6 * maxSourceBytes + 1024;
const utf8Bytes = (text) => new TextEncoder().encode(text).length;

const logStreams = new Map([
  ["app.log", "log-app"], ["aws-changes.log", "log-changes"], ["cloudtrail-events.log", "log-trail"],
]);

const reads = new Map([
  [functions, "list"],
  [configuration, "configuration"],
  [source, "source"],
  ["/practice/recovery-snapshot", "recovery-snapshot"],
  ["/practice/device-setpoint", "device-setpoint"],
  ["/practice/defense-readback", "defense-readback"],
  ["/practice/evidence-snapshot", "evidence-snapshot"],
  ["/practice/s3/buckets", "s3-list"],
  [`/${practiceBucket}?list-type=2`, "s3-objects"],
  [storagePath, "s3-read"],
  [`/${practiceBucket}/incident-report.txt`, "s3-incident"],
]);

// A console operation is data for an isolated guest, never a URL or request to forward.
export function consoleOperation(path, { method = "GET", body, headers } = {}, say = (ja) => ja) {
  const read = reads.get(path);
  if (method === "GET" && body === undefined && read) return { kind: read };
  if (method === "POST" && path === "/") return awsOperation(headers, body);
  if (method === "PUT" && path === source) return sourceReplacement(body, say);
  if (method === "PUT" && path === storagePath &&
      new Headers(headers).get("Content-Type") === "application/xml") {
    return { kind: "s3-write", block: storageSettings(body) };
  }
  throw new TypeError(say("この操作は冷蔵庫の実践モードでは利用できません。", "This operation is not available in practice mode."));
}

function awsOperation(headers, body) {
  switch (new Headers(headers).get("X-Simulator-Service")) {
    case "iam": return iamAccessOperation(headers, body);
    case "cloudtrail": return lookupEventsOperation(headers, body);
    default: return readLogOperation(headers, body);
  }
}

// The event history has one fixed read of this exercise's own trail. There is no
// lookup filter, cursor or write to pass on.
function lookupEventsOperation(headers, body) {
  const h = new Headers(headers);
  if (
    body !== "{}" ||
    h.get("X-Simulator-Region") !== "ap-northeast-1" ||
    h.get("Content-Type") !== "application/x-amz-json-1.1" ||
    h.get("X-Amz-Target") !== lookupEventsTarget
  ) {
    throw new TypeError("Invalid CloudTrail request.");
  }
  return { kind: "trail-events" };
}

// The code itself is not judged here. Only the format decides whether it is saved.
export const notDeployedFormat = (say) => say(
  "デプロイされませんでした。コードは空にせず、UTF-8 で 16 KiB 以内にしてください。",
  "Not deployed. The code must be non-empty UTF-8 text of at most 16 KiB.",
);

function sourceReplacement(body, say) {
  if (typeof body !== "string" || utf8Bytes(body) > maxBodyBytes) {
    throw new TypeError(notDeployedFormat(say));
  }
  const data = JSON.parse(body);
  if (
    !data ||
    Object.keys(data).length !== 2 ||
    typeof data.Source !== "string" ||
    typeof data.RevisionId !== "string" ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(data.RevisionId)
  ) {
    throw new TypeError(say(
      "デプロイされませんでした。関数を開き直してから編集してください。",
      "Not deployed. Reopen the function before you edit it.",
    ));
  }
  // Save one canonical Python file format. Editors may change CRLF or the
  // final blank lines without changing the code.
  const source = data.Source.replaceAll("\r\n", "\n");
  let end = source.length;
  while (end > 0 && source[end - 1] === "\n") end--;
  const saved = `${source.slice(0, end)}\n`;
  const bytes = new TextEncoder().encode(saved);
  // Encoding replaces a broken character, so the saved code would differ.
  if (!saved.trim() || bytes.length > maxSourceBytes || new TextDecoder().decode(bytes) !== saved) {
    throw new TypeError(notDeployedFormat(say));
  }
  return { kind: "replace-source", revision: data.RevisionId, source: saved };
}

// The upstream CloudWatch view sends SDK-shaped messages. Cross the boundary
// with only the selected fixed read, never caller-provided paths or bodies.
function readLogOperation(headers, body) {
  if (typeof body !== "string" || body.length > 512) throw new TypeError("Invalid Logs request.");
  const h = new Headers(headers);
  if (
    h.get("X-Simulator-Service") !== "logs" ||
    h.get("X-Simulator-Region") !== "ap-northeast-1" ||
    h.get("Content-Type") !== "application/x-amz-json-1.1"
  ) {
    throw new TypeError("Invalid Logs scope.");
  }
  const target = h.get("X-Amz-Target");
  const data = JSON.parse(body);
  const kind = data && logReadKind(target, data, Object.keys(data).length);
  if (kind) return { kind };
  throw new TypeError("CloudWatch Logs はこの演習のログの読み取り専用です。");
}

function logReadKind(target, data, fields) {
  if (target === "Logs_20140328.DescribeLogGroups" && fields === 1 && data.limit === 50) {
    return "log-groups";
  }
  if (data.logGroupName !== "/tenkacloud/keep-it-cold") return undefined;
  if (target === "Logs_20140328.DescribeLogStreams" && fields === 2 && data.limit === 50) {
    return "log-streams";
  }
  if (
    target === "Logs_20140328.GetLogEvents" &&
    fields === 4 &&
    data.limit === 100 &&
    data.startFromHead === false
  ) {
    return logStreams.get(data.logStreamName);
  }
  return undefined;
}

// Only the four boolean values cross the VM mailbox; XML never crosses as input.
function storageSettings(body) {
  const root = typeof body === "string" && body.length <= 512 &&
    /^<PublicAccessBlockConfiguration>([^]*)<\/PublicAccessBlockConfiguration>$/.exec(body);
  let input = root && root[1];
  const flags = {};
  while (input) {
    const field = /^<([A-Za-z]+)>(true|false)<\/\1>/.exec(input);
    if (!field || !blockFlags.includes(field[1]) || Object.hasOwn(flags, field[1])) break;
    flags[field[1]] = field[2] === "true";
    input = input.slice(field[0].length);
  }
  if (input !== "" || Object.keys(flags).length !== blockFlags.length) {
    throw new TypeError("Invalid bucket public access block settings.");
  }
  return flags;
}


// Only typed user/key metadata operations reach the guest's loopback IAM API.
// No secret, URL, credential or arbitrary form body is passed across the mailbox.
function iamAccessOperation(headers, body) {
  if (!(body instanceof URLSearchParams) || body.toString().length > 512 ||
      new Headers(headers).get("Content-Type") !== "application/x-www-form-urlencoded") {
    throw new TypeError("Invalid IAM request.");
  }
  const action = body.get("Action");
  const allowed = {
    ListUsers: ["MaxItems", "Marker"],
    ListAccessKeys: ["UserName", "MaxItems", "Marker"],
    UpdateAccessKey: ["UserName", "AccessKeyId", "Status"],
  }[action];
  if (!Array.isArray(allowed) || body.get("Version") !== "2010-05-08" ||
      [...body.keys()].some((k) => body.getAll(k).length !== 1 ||
        !["Action", "Version", ...allowed].includes(k))) throw new TypeError("Invalid IAM scope.");
  if (action === "ListUsers") return { kind: "iam-list-users", iam: { marker: body.get("Marker") || "" } };
  const userName = body.get("UserName") || "";
  if (action === "ListAccessKeys") return { kind: "iam-list-keys", iam: { userName, marker: body.get("Marker") || "" } };
  return { kind: "iam-update-key", iam: { userName, keyId: body.get("AccessKeyId") || "", status: body.get("Status") || "" } };
}
