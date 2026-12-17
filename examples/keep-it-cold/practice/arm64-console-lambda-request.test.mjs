import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { createArm64LambdaRequest } from "./arm64-console-lambda-request.mjs";

const root = "/2015-03-31/functions";
const name = "keep-it-cold-controller";
const config = root + "/" + name + "/configuration";
const source = "/_simulator/v1/lambda/" + name + "/source";
const starter = await readFile(new URL("./guest/seed/controller.py", import.meta.url), "utf8");
const repaired = starter.replace("    # query = (", "    query = (");
const revision = "a".repeat(32);
const sourceHeaders = {
  "Content-Type": "application/json", "X-Simulator-Region": "us-east-1", "X-Simulator-Principal": "fridge-participant",
};
const apiHeaders = { ...sourceHeaders, "X-Simulator-Service": "lambda" };
const edit = (Source, RevisionId = revision) => ({
  method: "PUT", headers: sourceHeaders, body: JSON.stringify({ Source, RevisionId }),
});

test("stock Lambda editor sends a revision, never the source text, to the participant process", async () => {
  const calls = [];
  const item = { FunctionName: name, RevisionId: revision, Handler: "index.handler" };
  const request = createArm64LambdaRequest({
    async lambda(...args) {
      calls.push(args);
      switch (args[0]) {
        case "lambda-list": return { status: 200, data: { Functions: [item] } };
        case "lambda-configuration": return { status: 200, data: item };
        case "lambda-source": return { status: 200, data: { ...item, Path: "index.py", Source: starter } };
        case "lambda-repair": return { status: 200, data: { ...item, Path: "index.py", Source: repaired, RevisionId: "b".repeat(32) } };
        default: assert.fail("unexpected operation");
      }
    },
  });
  assert.deepEqual(await (await request(root, { headers: apiHeaders })).json(), { Functions: [item] });
  const current = await (await request(config, { headers: apiHeaders })).json();
  const draft = await (await request(source, { headers: sourceHeaders })).json();
  assert.equal(current.RevisionId, draft.RevisionId);
  assert.equal(draft.Source, starter);
  const saved = await (await request(source, edit(repaired.trimEnd().replaceAll("\n", "\r\n"), draft.RevisionId))).json();
  assert.notEqual(saved.RevisionId, current.RevisionId);
  assert.equal(saved.Source, repaired);
  assert.equal(saved.Path, "index.py");
  assert.deepEqual(calls, [
    ["lambda-list", ""], ["lambda-configuration", ""], ["lambda-source", ""], ["lambda-repair", revision],
  ]);
});

test("the editor rejects other edits, operations, identities, and malformed or duplicate fields before VM dispatch", async () => {
  const request = createArm64LambdaRequest({ lambda: () => assert.fail("unexpected participant request") });
  for (const body of [starter, repaired + "# other\n", repaired.slice(0, -3), "", null, 1, " ".repeat(17000)]) {
    assert.equal((await request(source, edit(body))).status, 400);
  }
  for (const id of ["", "a".repeat(31), revision + "0", "x".repeat(32), 42, null]) {
    assert.equal((await request(source, edit(repaired, id))).status, 400);
  }
  const valid = edit(repaired);
  // Construct deliberately malformed request fixtures; do not use a single
  // replacement as though it were an escaping or validation operation.
  assert.equal(valid.body[0], "{");
  const fields = valid.body.slice(1);
  for (const body of ["{", "null", "[]", `{"Source":"other",${fields}`, `{"extra":true,${fields}`]) {
    assert.equal((await request(source, { ...valid, body })).status, 400);
  }
  for (const options of [
    { headers: sourceHeaders, method: "GET", body: "not empty" },
    { ...valid, method: "POST" },
    { ...valid, headers: { ...sourceHeaders, "X-Simulator-Principal": "other" } },
    { ...valid, headers: { ...sourceHeaders, "X-Simulator-Region": "us-west-2" } },
    { ...valid, headers: { ...sourceHeaders, "Content-Type": "text/plain" } },
    { ...valid, headers: { ...sourceHeaders, "X-Unexpected": "ignored" } },
  ]) {
    assert.equal((await request(source, options)).ok, false);
  }
  for (const path of [root, config, source + "?extra=1", source.replace(name, "other"), root + "/" + name + "/code"]) {
    assert.equal((await request(path, valid)).ok, false);
  }
  assert.equal(await request("/"), null);
});

test("a stale deployment fails visibly, without retry or native error disclosure", async () => {
  let attempts = 0;
  const request = createArm64LambdaRequest({ async lambda() {
    attempts++;
    return { status: 412, data: { message: "private server error" } };
  } }, { lang: "ja" });
  const response = await request(source, edit(repaired));
  assert.equal(response.status, 412);
  assert.match((await response.json()).message, /開き直し/);
  assert.equal(attempts, 1);
});

test("aborting the editor during digest or dispatch cannot send a repair or confirm a stale result", async () => {
  const abort = new AbortController();
  const request = createArm64LambdaRequest({ lambda: () => assert.fail("aborted repair sent") }, { signal: abort.signal });
  const pending = request(source, edit(repaired));
  abort.abort();
  await assert.rejects(pending, { name: "AbortError" });

  const closed = new AbortController();
  const read = createArm64LambdaRequest({ async lambda() {
    closed.abort();
    return { status: 200, data: {} };
  } });
  await assert.rejects(read(source, { headers: sourceHeaders, signal: closed.signal }), { name: "AbortError" });
});
