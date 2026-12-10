import assert from "node:assert/strict";
import test from "node:test";
import { consoleOperation, functionName } from "./console-contract.mjs";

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
    source: "def handler(event, context): return 4",
  });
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
