import assert from "node:assert/strict";
import test from "node:test";
import { bindArm64ConsoleSession } from "./arm64-console-session.mjs";
import { createArm64ConsoleTransport } from "./arm64-console-transport.mjs";

const lookup = (body, headers = {}) => ({
  method: "POST",
  headers: {
    "Content-Type": "application/x-amz-json-1.1",
    "X-Amz-Target": "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents",
    "X-Simulator-Service": "cloudtrail",
    "X-Simulator-Region": "us-east-1",
    ...headers,
  },
  body: JSON.stringify(body),
});
const byKey = { AttributeKey: "AccessKeyId", AttributeValue: "SIMK0123456789ABCDEF" };
const page = { Events: [{ EventId: "e1" }], NextToken: "older" };

// The private pipe to the guest, answered by one function.
function guest(answer) {
  let replies;
  const packets = [];
  const session = bindArm64ConsoleSession({
    stdout: new ReadableStream({ start(controller) { replies = controller; } }),
    stderr: new ReadableStream(),
    stdin: new WritableStream({
      write(data) {
        const packet = JSON.parse(new TextDecoder().decode(data));
        if (packet.action !== "status") packets.push(packet);
        const reply = packet.action === "status" ? { ok: true } : answer(packet);
        replies.enqueue(new TextEncoder().encode(JSON.stringify(reply) + "\n"));
      },
    }),
  });
  return { packets, session, transport: createArm64ConsoleTransport(session) };
}

test("the event history page crosses to the guest as one typed lookup", async () => {
  const { packets, transport } = guest(() => ({ ok: true, trail: { status: 200, data: page } }));
  const services = (await (await transport.request("/_simulator/v1/capabilities")).json()).services;
  assert.deepEqual(services.cloudtrail, { eventHistory: true });
  assert.deepEqual(await (await transport.request("/", lookup({}))).json(), page);
  assert.equal((await transport.request("/", lookup({ LookupAttributes: [byKey], NextToken: "older" }))).status, 200);
  const sent = [
    { action: "trail-events", lookup: { key: "", value: "", token: "" } },
    { action: "trail-events", lookup: { key: byKey.AttributeKey, value: byKey.AttributeValue, token: "older" } },
  ];
  assert.deepEqual(packets, sent);
  for (const [request, status] of [
    [lookup({}, { "X-Amz-Target": "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.StopLogging" }), 403],
    [lookup({}, { "X-Simulator-Region": "ap-northeast-1" }), 400],
    [lookup({ LookupAttributes: [byKey, byKey] }), 403],
    [lookup({ LookupAttributes: [{ AttributeKey: "ResourceName", AttributeValue: "x" }] }), 403],
    [lookup({ LookupAttributes: [{ AttributeKey: "EventName" }] }), 403],
    [lookup({ StartTime: 1 }), 403],
    [lookup({ NextToken: "../" }), 403],
    [lookup([]), 403],
  ]) assert.equal((await transport.request("/", request)).status, status);
  assert.deepEqual(packets, sent);
});

test("a refused or unreadable event history is never an empty one", async () => {
  for (const status of [400, 401, 403]) {
    const { transport } = guest(() => ({ ok: true, trail: { status, data: {} } }));
    const response = await transport.request("/", lookup({}));
    assert.equal(response.status, status);
    assert.equal((await response.json()).Events, undefined);
  }
  const { transport } = guest(() => ({ ok: false }));
  assert.equal((await transport.request("/", lookup({}))).status, 502);
  const broken = guest(() => ({ ok: true, trail: { status: 200, data: {} } }));
  await assert.rejects(broken.transport.request("/", lookup({})), /Could not verify/);
  await assert.rejects(broken.session.trail({ key: "Other", value: "x", token: "" }), /Unknown console event lookup/);
});
