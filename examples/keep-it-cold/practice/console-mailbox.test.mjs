import assert from "node:assert/strict";
import test from "node:test";
import { consoleRequest, withPracticeInvocation } from "./console-mailbox.mjs";

const list = "/2015-03-31/functions";
const response = (status, body) => new TextEncoder().encode(JSON.stringify({ status, body }));
test("a request uses only one bounded, typed guest mailbox and returns data", async () => {
  const request = consoleRequest({
    create_file: async (name, data) => {
      assert.equal(name, "/console-request-1.json");
      assert.deepEqual(JSON.parse(new TextDecoder().decode(data)), { kind: "list" });
    },
    read_file: async (name) => {
      assert.equal(name, "/console-reply-1.json");
      return response(200, { Functions: [] });
    },
  });
  assert.deepEqual(await (await request(list)).json(), { Functions: [] });
});
test("a failed operation keeps the mailbox usable only if the guest acknowledges it", async () => {
  let reads = 0;
  const request = consoleRequest({
    create_file: async () => undefined,
    read_file: async () => (++reads === 1 ? response(412, {}) : response(200, {})),
  });
  await assert.rejects(request(list), /412/);
  assert.equal((await request(list)).status, 200);
});
test("an uncertain timeout cannot be followed by another request in the same mailbox", async () => {
  let t = 0;
  const request = consoleRequest(
    {
      create_file: async () => undefined,
      read_file: async () => {
        const e = new Error();
        e.message = "File not found";
        throw e;
      },
    },
    { wait: async () => { t += 18_000; }, now: () => t },
  );
  await assert.rejects(request(list), /応答しません/);
  await assert.rejects(request(list), /再起動/);
});

const testFunction = "keep-it-cold-controller";
const testPath = `/2015-03-31/functions/${testFunction}/invocations`;
const invokeOptions = {
  method: "POST",
  headers: {
    "Content-Type": "application/json",
    "X-Simulator-Service": "lambda",
    "X-Simulator-Region": "ap-northeast-1",
  },
  body: '{"operation":"read-temperature","sampleC":6}',
};
const saved = { RevisionId: "saved-1", Setpoint: "4", Mode: "kitchen-service", Source: "# saved" };

test("practice Test forwards the event through the isolated worker and rereads the revision", async () => {
  let reads = 0;
  const invoke = withPracticeInvocation(
    async (path) => {
      assert.equal(path, "/practice/recovery-snapshot");
      reads++;
      return Response.json(saved);
    },
    async (snapshot, event) => {
      assert.deepEqual(snapshot, saved);
      assert.equal(event.sampleC, 6);
      return { revision: snapshot.RevisionId, outcome: { ok: true, simulatedSampleC: 6 } };
    },
    testFunction,
  );
  const response = await invoke(testPath, invokeOptions);
  assert.equal(response.status, 200);
  assert.equal(response.headers.has("X-Amz-Function-Error"), false);
  assert.deepEqual(await response.json(), { ok: true, simulatedSampleC: 6 });
  assert.equal(reads, 2);
});

test("discovers a concurrent deploy rather than reporting the earlier result", async () => {
  let reads = 0;
  const invoke = withPracticeInvocation(
    async () => Response.json({ ...saved, RevisionId: `saved-${++reads}` }),
    async () => ({ revision: "saved-1", outcome: { ok: true } }),
    testFunction,
  );
  await assert.rejects(invoke(testPath, invokeOptions), /changed/);
});

test("ordinary rejection is distinct from handler failure", async () => {
  const missing = { ...invokeOptions, body: '{"operation":"read-temperature"}' };
  const outcome = { ok: false, status: "invalid-sample" };
  const request = async () => Response.json(saved);
  const rejected = await withPracticeInvocation(
    request,
    async () => ({ revision: saved.RevisionId, outcome }),
    testFunction,
  )(testPath, missing);
  assert.deepEqual(await rejected.json(), outcome);
  assert.equal(rejected.headers.has("X-Amz-Function-Error"), false);
  const crashed = await withPracticeInvocation(request, async () => {
    throw new Error("private worker diagnostic");
  }, testFunction)(testPath, missing);
  assert.equal(crashed.headers.get("X-Amz-Function-Error"), "Unhandled");
  assert.doesNotMatch(await crashed.text(), /private worker diagnostic/);
});

test("other requests retain the original mailbox restrictions and invalid scope never runs", async () => {
  const invoke = withPracticeInvocation(
    async () => { throw new Error("original mailbox"); },
    async () => { throw new Error("should not run"); },
    testFunction,
  );
  await assert.rejects(invoke(testPath.replace(testFunction, "other-function"), invokeOptions), /original mailbox/);
  await assert.rejects(invoke(testPath, { ...invokeOptions, headers: {} }), /Invalid Lambda scope/);
  await assert.rejects(invoke(testPath, { ...invokeOptions, body: " ".repeat(4097) }), /event size/);
});
