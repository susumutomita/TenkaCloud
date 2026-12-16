import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { onRequest } from "../../../functions/keep-it-cold/arm64-image.js";

const disk = "https://preview.example/keep-it-cold/arm64-image";
const bytes = Uint8Array.of(6, 12, 18, 24);
const sha = createHash("sha256").update(bytes).digest("hex");

test("Pages route reads only static manifest and verified part, preserving byte-range contracts", async () => {
  const requests = [];
  const env = { ASSETS: { async fetch(request) {
    requests.push(request);
    if (request.url.endsWith("arm64-disk-manifest.json")) {
      return Response.json({ byteLength: bytes.length, hashes: [sha] });
    }
    return new Response(bytes);
  } } };
  const r = await onRequest({ request: new Request(disk + "?kwb=65536000", { headers: { Range: "bytes=1-2", Cookie: "unrelated=1" } }), env });
  assert.equal(r.status, 206);
  assert.equal(r.headers.get("Content-Range"), "bytes 1-2/4");
  assert.deepEqual([...new Uint8Array(await r.arrayBuffer())], [12, 18]);
  assert.deepEqual(requests.map(req=>req.url), [
    "https://preview.example/keep-it-cold/arm64-disk-manifest.json",
    "https://preview.example/keep-it-cold/arm64-parts/" + sha + ".part",
  ]);
  assert.ok(requests.every(req=>req.redirect === "manual"&&!req.headers.has("Cookie")&&!req.headers.has("Range")));
});

test("unstaged route refuses requests without affecting existing static practice", async () => {
  const env = { ASSETS: { fetch: async () => new Response("<!doctype html>", { headers: { "Content-Type": "text/html" } }) } };
  assert.equal((await onRequest({ request: new Request(disk), env })).status, 404);
  assert.equal((await onRequest({ request: new Request(disk, { method: "POST" }), env })).status, 405);
  assert.equal((await onRequest({ request: new Request(disk + "?manifest=user-value"), env })).status, 404);
  assert.equal((await onRequest({ request: new Request(disk + "?kwb=123"), env })).status, 404);
  assert.equal((await onRequest({ request: new Request(disk + "?kwb=123&kwb=456", { headers: { Range: "bytes=1-2" } }), env })).status, 404);
});

test("Pages rejects asset redirects rather than following them", async () => {
  const env = { ASSETS: { fetch: async () => Response.redirect("https://elsewhere.example/data", 302) } };
  assert.equal((await onRequest({ request: new Request(disk), env })).status, 404);
});
