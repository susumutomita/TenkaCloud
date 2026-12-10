import assert from "node:assert/strict";
import test from "node:test";
import { consoleRequest } from "./console-mailbox.mjs";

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
