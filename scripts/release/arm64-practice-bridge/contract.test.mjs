import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, mkdir, open, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { proxyOptions } from "./https-proxy.mjs";
import { verifyRouted } from "./routed-proof.mjs";

const hash = (data) => createHash("sha256").update(data).digest("hex");

test("loopback static routing never forwards auth, cookies, or an arbitrary host", () => {
  const headers = { range: "bytes=0-10", authorization: "not sent", cookie: "not sent", host: "elsewhere.invalid" };
  assert.deepEqual(proxyOptions({ method: "GET", url: "/keep-it-cold/arm64-image?kwb=local", headers }, 8789),
    { method: "GET", hostname: "127.0.0.1", port: 8789, path: "/keep-it-cold/arm64-image?kwb=local",
      headers: { host: "127.0.0.1:8789", range: "bytes=0-10" } });
  for (const url of ["/api/recovery", "/keep-it-cold/../elsewhere", "https://elsewhere.invalid/keep-it-cold/"]) {
    assert.equal(proxyOptions({ method: "GET",url,headers },8789),null);
  }
  assert.equal(proxyOptions({ method: "POST", url: "/keep-it-cold/", headers },8789),null);
});

test("exact routed proof rejects wrong bytes, absent headers or non-206 range", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "cold-route-test-only-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const origin = "https://127.0.0.1:30000";
  const step = 4 * 1024 * 1024;
  const length = step + 120;
  const first = Buffer.from("ends!");
  const second = Buffer.from("first0123456");
  const disk = join(root, "disk");
  await mkdir(join(disk, "arm64-parts"), { recursive: true });
  const a = await open(join(disk, "arm64-parts", "a.part"), "w");
  await a.write(first, 0, first.length, step - 5);
  await a.close();
  await writeFile(join(disk, "arm64-parts", "b.part"), second);
  await writeFile(join(disk, "arm64-disk-manifest.json"), JSON.stringify({ byteLength: length, hashes: ["a", "b"] }));
  const assets = { "arm64-assets.json": "test only manifest", "arm64-practice.mjs": "test only JS", "embedded-console.js": "test only UI" };
  const manifest = JSON.stringify({ files: Object.fromEntries(Object.entries(assets).map(([k,v])=>["runtime/"+k,hash(v)])) });
  await writeFile(join(root, "release-manifest.json"), manifest);
  const pin = hash(manifest);
  const selector = "practice/arm64-" + pin.slice(0, 20) + "/";
  const prefix = "/keep-it-cold/";
  let fault = "";
  t.mock.method(globalThis, "fetch", async (url, options) => {
    assert.ok(url.startsWith(origin + prefix));
    assert.equal(options.redirect, "error");
    const path = new URL(url).pathname.slice(prefix.length);
    if (path === "") return new Response(null, {headers: {
      "cross-origin-opener-policy": fault === "header" ? "unsafe-none" : "same-origin",
      "cross-origin-embedder-policy": "require-corp",
    }});
    if (path === "practice-config.js") return new Response(
      'export const practiceHref = "./' + selector + '";\nexport const practiceEntry = "arm64-practice.mjs";\n');
    if (path.startsWith(selector)) return new Response(fault === "js" ? "other bytes" : assets[path.slice(selector.length)]);
    assert.equal(path, "arm64-image");
    if (options.method === "HEAD") return new Response(null, { headers: {
      "content-length": String(length), "accept-ranges": "bytes", "cross-origin-resource-policy": "same-origin",
    } });
    if (options.headers.Range.endsWith("-")) return new Response("none", { status: 416, headers: {
      "content-range": `bytes */${length}`,
    } });
    const data = fault === "body" ? Buffer.alloc(17) : Buffer.concat([first,second]);
    return new Response(data, { status: fault === "range" ? 200 : 206, headers: {
      "content-range": `bytes ${step - 5}-${step + 11}/${length}`, "content-length": "17",
    } });
  });
  await verifyRouted(origin,root,pin);
  for (fault of ["header","js","range","body"]) await assert.rejects(verifyRouted(origin,root,pin));
});
