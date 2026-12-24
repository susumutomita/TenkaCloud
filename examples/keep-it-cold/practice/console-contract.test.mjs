import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { consoleOperation, functionName, lookupEventsTarget, practiceBucket } from "./console-contract.mjs";

const functions = "/2015-03-31/functions";
const source = `/_simulator/v1/lambda/${functionName}/source`;
test("reads the one function without forwarding paths, headers or credentials", () => {
  assert.deepEqual(consoleOperation(functions, { headers: { Authorization: "not-forwarded" } }), {
    kind: "list",
  });
  assert.deepEqual(consoleOperation(`${functions}/${functionName}/configuration`), {
    kind: "configuration",
  });
  assert.deepEqual(consoleOperation(source), { kind: "source" });
});
test("preserves only source and revision in a replacement operation", () => {
  const body = JSON.stringify({ Source: "def handler(event, context): return 4", RevisionId: "r-1" });
  assert.deepEqual(consoleOperation(source, { method: "PUT", body }), {
    kind: "replace-source",
    revision: "r-1",
    source: "def handler(event, context): return 4\n",
  });
});
test("the editor can change line endings without changing the exercise's pinned repair", () => {
  const initial = readFileSync(new URL("./guest/seed/controller.py", import.meta.url), "utf8");
  const fixed = initial.replace("    # query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))", "    query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))");
  assert.notEqual(initial, fixed);
  const submit = (input) => consoleOperation(source, {
    method: "PUT",
    body: JSON.stringify({ Source: input, RevisionId: "r-1" }),
  }).source;
  for (const input of [fixed, fixed.trimEnd(), fixed.replaceAll("\n", "\r\n"), `${fixed}\n`]) {
    assert.equal(submit(input), fixed);
  }
  const wrongEdit = fixed.replace("WHERE name = ?", "WHERE quantity = ?");
  assert.equal(submit(wrongEdit), wrongEdit, "Do not silently turn another edit into the repair");
});
test("refuses all other functions, absolute URLs, queries and runtime operations", () => {
  for (const [path, options] of [
    [functions, { method: "POST" }],
    [`${functions}/${functionName}/invocations`, { method: "POST" }],
    [`${functions}/another/configuration`, {}],
    [`https://example.invalid${source}`, {}],
    [`${source}?region=other`, {}],
    [source.replace(functionName, "another"), {}],
    [source, { method: "DELETE" }],
  ]) {
    assert.throws(() => consoleOperation(path, options));
  }
});
test("rejects extra fields, oversized or malformed input, and absent revisions", () => {
  for (const body of [
    "{}",
    "[]",
    "{",
    JSON.stringify({ Source: "a", RevisionId: "r", token: "ignored" }),
    JSON.stringify({ Source: "a", RevisionId: "" }),
    JSON.stringify({ Source: "あ".repeat(6000), RevisionId: "r" }),
  ]) {
    assert.throws(() => consoleOperation(source, { method: "PUT", body }));
  }
});
test("the size limit applies to the code, not to its JSON escapes", () => {
  const deploy = (Source, say) => consoleOperation(source, {
    method: "PUT", body: JSON.stringify({ Source, RevisionId: "r" }),
  }, say);
  const largest = '"'.repeat(16 * 1024 - 1);
  assert.equal(deploy(largest).source, `${largest}\n`);
  for (const refused of [`${largest}"`, "", "\n \n", "# \ud800"]) {
    assert.throws(() => deploy(refused, (_ja, en) => en), /^TypeError: Not deployed\./);
    assert.throws(() => deploy(refused), /^TypeError: デプロイされませんでした。/);
  }
});

const group = "/tenkacloud/keep-it-cold";
const api = (target, data, path = "/", region = "ap-northeast-1") =>
  consoleOperation(path, {
    method: "POST",
    headers: {
      "X-Simulator-Service": "logs",
      "X-Simulator-Region": region,
      "X-Amz-Target": "Logs_20140328." + target,
      "Content-Type": "application/x-amz-json-1.1",
    },
    body: JSON.stringify(data),
  });
const app = { logGroupName: group, logStreamName: "app.log", startFromHead: false, limit: 100 };
test("CloudWatch requests map to exactly five fixed reads", () => {
  assert.deepEqual(api("DescribeLogGroups", { limit: 50 }), { kind: "log-groups" });
  assert.deepEqual(api("DescribeLogStreams", { logGroupName: group, limit: 50 }), {
    kind: "log-streams",
  });
  assert.deepEqual(api("GetLogEvents", app), { kind: "log-app" });
  assert.deepEqual(api("GetLogEvents", { ...app, logStreamName: "aws-changes.log" }), {
    kind: "log-changes",
  });
  assert.deepEqual(api("GetLogEvents", { ...app, logStreamName: "cloudtrail-events.log" }), {
    kind: "log-trail",
  });
});
test("the event history is one fixed read that carries no filter, cursor or write", () => {
  const headers = {
    "X-Simulator-Service": "cloudtrail", "X-Simulator-Region": "ap-northeast-1",
    "X-Amz-Target": lookupEventsTarget, "Content-Type": "application/x-amz-json-1.1",
  };
  const lookup = (change = {}, body = "{}", path = "/") =>
    consoleOperation(path, { method: "POST", headers: { ...headers, ...change }, body });
  assert.deepEqual(lookup(), { kind: "trail-events" });
  assert.deepEqual(consoleOperation("/practice/evidence-snapshot"), { kind: "evidence-snapshot" });
  assert.throws(() => lookup({}, '{"NextToken":"older-events"}'));
  assert.throws(() => lookup({}, '{"LookupAttributes":[]}'));
  assert.throws(() => lookup({ "X-Simulator-Region": "us-east-1" }));
  assert.throws(() => lookup({ "X-Amz-Target": lookupEventsTarget.replace("LookupEvents", "StopLogging") }));
  assert.throws(() => lookup({ "X-Simulator-Service": "logs" }));
  assert.throws(() => lookup({}, "{}", "/other"));
  assert.throws(() => consoleOperation("/practice/evidence-snapshot", { method: "PUT", body: "{}" }));
});
test("CloudWatch cannot send arbitrary resources, cursors, URLs or writes", () => {
  for (const data of [
    { ...app, logGroupName: group + "-other" },
    { ...app, logStreamName: "other.log" },
    { ...app, nextToken: "anything" },
    { ...app, limit: 500 },
    { ...app, startFromHead: true },
    { ...app, unmask: true },
  ]) assert.throws(() => api("GetLogEvents", data));
  for (const action of ["CreateLogGroup", "DeleteLogGroup", "PutLogEvents"]) {
    assert.throws(() => api(action, app));
  }
  assert.throws(() => api("GetLogEvents", app, "https://example.invalid/"));
  assert.throws(() => api("GetLogEvents", app, "/", "us-west-1"));
});

test("S3 console uses native-shaped reads and only sends the selected bucket's four settings", () => {
  const path = `/${practiceBucket}?publicAccessBlock`;
  const flags = { BlockPublicAcls: true, IgnorePublicAcls: false, BlockPublicPolicy: true, RestrictPublicBuckets: false };
  const fields = Object.entries(flags).map(([n, v]) => `<${n}>${v}</${n}>`).join("");
  const xml = `<PublicAccessBlockConfiguration>${fields}</PublicAccessBlockConfiguration>`;
  const put = { method: "PUT", headers: { "Content-Type": "application/xml" }, body: xml };
  assert.deepEqual(consoleOperation("/practice/s3/buckets"), { kind: "s3-list" });
  assert.deepEqual(consoleOperation(`/${practiceBucket}?list-type=2`), { kind: "s3-objects" });
  assert.deepEqual(consoleOperation(path), { kind: "s3-read" });
  assert.deepEqual(consoleOperation(path, put), { kind: "s3-write", block: flags });
  assert.throws(() => consoleOperation("/other?publicAccessBlock", put));
  assert.throws(() => consoleOperation(`/${practiceBucket}?policy`, put));
  assert.throws(() => consoleOperation(path, { method: "DELETE" }));
  assert.throws(() => consoleOperation(path, { ...put, body: xml.replace("<IgnorePublicAcls>false</IgnorePublicAcls>", "") }));
});

test("IAM console submits only typed access-key metadata operations", () => {
  const headers = { "X-Simulator-Service": "iam", "Content-Type": "application/x-www-form-urlencoded" };
  const post = (fields) => consoleOperation("/", {method:"POST", headers,
    body:new URLSearchParams({Version:"2010-05-08",...fields})});
  assert.deepEqual(post({Action:"ListUsers"}), {kind:"iam-list-users",iam:{marker:""}});
  assert.deepEqual(post({Action:"ListAccessKeys",UserName:"tc-keep-it-cold-operations",Marker:"next"}),
    {kind:"iam-list-keys",iam:{userName:"tc-keep-it-cold-operations",marker:"next"}});
  assert.deepEqual(post({Action:"UpdateAccessKey",UserName:"tc-keep-it-cold-operations",AccessKeyId:"SIMK0123456789ABCDEF",Status:"Inactive"}),
    {kind:"iam-update-key",iam:{userName:"tc-keep-it-cold-operations",keyId:"SIMK0123456789ABCDEF",status:"Inactive"}});
  assert.throws(() => post({Action:"CreateAccessKey",UserName:"tc-keep-it-cold-operations"}));
  assert.throws(() => post({Action:"UpdateAccessKey",UserName:"tc-keep-it-cold-operations",SecretAccessKey:"not-accepted"}));
});
