import assert from "node:assert/strict";
import test from "node:test";
import { createArm64ConsoleTransport } from "./arm64-console-transport.mjs";

const capabilities = "/_simulator/v1/capabilities";
const logout = "/_simulator/logout";
const logGroupRequest = {
  method: "POST",
  headers: {
    "X-Simulator-Region": "us-east-1",
    "X-Simulator-Service": "logs",
    "Content-Type": "application/x-amz-json-1.1",
    "X-Amz-Target": "Logs_20140328.DescribeLogGroups",
  },
  body: '{"limit":50}',
};

function fixture({ canSignOut = true } = {}) {
  let signedIn = false;
  const calls = [];
  const session = {
    async open() { calls.push("open"); signedIn = true; return true; },
    async status() { calls.push("status"); return signedIn; },
    async signOut() {
      calls.push("sign-out");
      if (canSignOut) signedIn = false;
      return canSignOut;
    },
    async readLogs(action) { calls.push(action); return { logGroups: [] }; },
    async close() { calls.push("close"); signedIn = false; },
  };
  return { calls, session };
}

test("advertises only logs after the native session confirms login", async () => {
  const { calls, session } = fixture();
  const transport = createArm64ConsoleTransport(session);
  assert.equal((await transport.request(capabilities)).status, 401);
  assert.equal(await transport.open(), true);
  const response = await transport.request(capabilities);
  assert.equal(response.headers.get("X-Simulator-Authentication"), "required");
  assert.deepEqual(await response.json(), {
    principal: "fridge-participant", services: { logs: { console: true } },
  });
  assert.deepEqual(await (await transport.request("/", logGroupRequest)).json(), { logGroups: [] });
  assert.deepEqual(calls, ["status", "open", "status", "status", "log-groups"]);
});

test("sign-out acknowledges only native success and revokes reads", async () => {
  const { session, calls } = fixture();
  const transport = createArm64ConsoleTransport(session);
  assert.equal(await transport.open(), true);
  assert.equal((await transport.request(logout, { method: "POST" })).status, 204);
  assert.equal((await transport.request("/", logGroupRequest)).status, 401);
  await transport.close();
  assert.deepEqual(calls, ["open", "sign-out", "status", "close"]);
});

test("writes and unrelated paths never become guest commands", async () => {
  const { calls, session } = fixture({ canSignOut: false });
  const transport = createArm64ConsoleTransport(session);
  await transport.open();
  await assert.rejects(transport.request("/unrelated", { method: "GET" }), /only reads/);
  await assert.rejects(transport.request("/", {
    ...logGroupRequest,
    headers: { ...logGroupRequest.headers, "X-Amz-Target": "Logs_20140328.CreateLogGroup" },
  }), /only reads/);
  assert.equal((await transport.request(logout, { method: "POST" })).status, 503);
  assert.deepEqual(calls, ["open", "status", "status", "sign-out"]);
});

test("an aborted call cannot send a new operation", async () => {
  const { calls, session } = fixture();
  const abort = new AbortController();
  const transport = createArm64ConsoleTransport(session, { signal: abort.signal });
  abort.abort();
  await assert.rejects(transport.request(capabilities), { name: "AbortError" });
  assert.deepEqual(calls, []);
});

test("closing a frame drops an in-flight response and closes its session only once", async () => {
  const { session, calls } = fixture();
  let finishRead, enteredRead;
  const entered = new Promise((resolve) => { enteredRead = resolve; });
  session.readLogs = (action) => {
    calls.push(action);
    enteredRead();
    return new Promise((resolve) => { finishRead = resolve; });
  };
  const transport = createArm64ConsoleTransport(session);
  await transport.open();
  const pending = transport.request("/", logGroupRequest);
  await entered;
  const closing = transport.close();
  assert.equal(transport.close(), closing);
  await closing;
  finishRead({ logGroups: [] });
  await assert.rejects(pending, { name: "AbortError" });
  await assert.rejects(transport.open(), { name: "AbortError" });
  await assert.rejects(transport.request(capabilities), { name: "AbortError" });
  assert.deepEqual(calls, ["open", "status", "log-groups", "close"]);
});

test("stock S3 routes read native state and send only fixed hardening commands", async () => {
  const { calls, session } = fixture();
  let saved = false;
  session.storage = async action => {
    calls.push(action);
    if (action === "storage-incident-note") return { status: 200, body: "Sanitized incident note" };
    if (action === "storage-block-enable") { saved = true; return { status: 204, body: "" }; }
    return { status: 200, body: saved ? "<BlockOn/>" : "<BlockOff/>" };
  };
  const bridge = createArm64ConsoleTransport(session);
  await bridge.open();
  const bucket = "/tc-keep-it-cold-defense-browser-retained";
  const path = bucket + "?publicAccessBlock";
  const fields = ["BlockPublicAcls", "IgnorePublicAcls", "BlockPublicPolicy", "RestrictPublicBuckets"];
  const write = (values) => ({
    method: "PUT", headers: { "Content-Type": "application/xml" },
    body: "<PublicAccessBlockConfiguration>" + values.map(([k, v]) => `<${k}>${v}</${k}>`).join("") + "</PublicAccessBlockConfiguration>",
  });
  assert.deepEqual((await (await bridge.request(capabilities)).json()).services.s3, { console: true });
  await bridge.request("/");
  await bridge.request(bucket + "?list-type=2&max-keys=1000");
  const note = await bridge.request(bucket + "/incident-report.txt");
  assert.match(note.headers.get("content-type"), /^text\/plain/);
  assert.equal(await note.text(), "Sanitized incident note");
  await assert.rejects(bridge.request(bucket + "/unrelated.txt"));
  assert.equal(await (await bridge.request(path)).text(), "<BlockOff/>");
  assert.equal((await bridge.request(path, write(fields.map(k => [k, false])))).status, 400);
  assert.equal((await bridge.request(path, write(fields.map(() => [fields[0], true])))).status, 400);
  await assert.rejects(bridge.request("/unrelated?publicAccessBlock", write(fields.map(k => [k, true]))));
  assert.equal((await bridge.request(path, write(fields.map(k => [k, true])))).status, 204);
  assert.equal(await (await bridge.request(path)).text(), "<BlockOn/>");
  assert.deepEqual(calls.filter(x => x.startsWith("storage")), [
    "storage-list", "storage-objects", "storage-incident-note", "storage-block-read", "storage-block-enable", "storage-block-read",
  ]);
});

test("stock IAM reads and exact deactivation use the participant pipe only", async () => {
  const { calls, session } = fixture();
  session.iam = async action => {
    calls.push(action);
    return { status: 200, xml: "<NativeResult/>" };
  };
  const bridge = createArm64ConsoleTransport(session);
  const options = (action, fields) => ({
    method: "POST",
    headers: { "X-Simulator-Service": "iam", "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ Action: action, Version: "2010-05-08", ...fields }),
  });
  const user = "tc-keep-it-cold-operations";
  const key = "SIMK1111111111111111";
  const read = options("ListAccessKeys", { UserName: user, MaxItems: "100" });
  assert.equal((await bridge.request("/", read)).status, 401);
  await bridge.open();
  assert.equal((await bridge.request("/", read)).status, 200);
  assert.equal((await bridge.request("/", options("UpdateAccessKey", { UserName: user, AccessKeyId: key, Status: "Inactive" }))).status, 200);
  assert.equal((await bridge.request("/", options("UpdateAccessKey", { UserName: user, AccessKeyId: key, Status: "Active" }))).status, 403);
  assert.equal((await bridge.request("/", options("CreateAccessKey", { UserName: user }))).status, 403);
  assert.deepEqual(calls.filter(action => action.startsWith("iam-")), ["iam-keys", "iam-deactivate:" + key]);
});
