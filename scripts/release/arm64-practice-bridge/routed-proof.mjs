import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { closeSync, openSync, readFileSync, readSync } from "node:fs";
import { join } from "node:path";

export const rootPath = "/keep-it-cold/";
const step = 4 * 1024 * 1024;
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const get = (origin, path, options) => fetch(origin + path, {
  ...options, redirect: "error", signal: AbortSignal.timeout(30000),
});

function slice(path, offset, bytes) {
  const stream = openSync(path, "r");
  const out = Buffer.alloc(bytes);
  try {
    assert.equal(readSync(stream, out, 0, bytes, offset), bytes);
    return out;
  } finally {
    closeSync(stream);
  }
}

async function readResponse(response, limit) {
  const chunks = [];
  let bytes = 0;
  for await (const chunk of response.body) {
    bytes += chunk.byteLength;
    assert.ok(bytes <= limit, "Response exceeded its proof budget");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

export async function verifyRouted(origin, cold, pin) {
  const manifest = readFileSync(join(cold, "release-manifest.json"));
  assert.equal(hash(manifest), pin);
  const entries = JSON.parse(manifest).files;
  const selector = "practice/arm64-" + pin.slice(0, 20) + "/";
  const home = await get(origin, rootPath, { method: "HEAD" });
  assert.equal(home.status, 200);
  assert.equal(home.headers.get("cross-origin-opener-policy"), "same-origin");
  assert.equal(home.headers.get("cross-origin-embedder-policy"), "require-corp");
  const config = await get(origin, rootPath + "practice-config.js");
  assert.equal(config.status, 200);
  assert.equal((await readResponse(config, 1024)).toString("utf8"),
    'export const practiceHref = "./' + selector + '";\nexport const practiceEntry = "arm64-practice.mjs";\n');
  for (const name of ["arm64-assets.json", "arm64-practice.mjs", "embedded-console.js"]) {
    const res = await get(origin, rootPath + selector + name);
    assert.equal(res.status, 200);
    assert.equal(hash(await readResponse(res, 5 * 1024 * 1024)), entries["runtime/" + name]);
  }

  const disk = JSON.parse(readFileSync(join(cold, "disk/arm64-disk-manifest.json")));
  assert.ok(disk.byteLength > step + 12);
  const path = rootPath + "arm64-image";
  const head = await get(origin, path, { method: "HEAD" });
  assert.equal(head.status, 200);
  assert.equal(head.headers.get("content-length"), String(disk.byteLength));
  assert.equal(head.headers.get("accept-ranges"), "bytes");
  assert.equal(head.headers.get("cross-origin-resource-policy"), "same-origin");
  const start = step - 5;
  const end = step + 11;
  const res = await get(origin, path, { headers: { Range: `bytes=${start}-${end}` } });
  assert.equal(res.status, 206);
  assert.equal(res.headers.get("content-range"), `bytes ${start}-${end}/${disk.byteLength}`);
  assert.equal(res.headers.get("content-length"), "17");
  const base = join(cold, "disk/arm64-parts");
  const expected = Buffer.concat([
    slice(join(base, disk.hashes[0] + ".part"), start, 5),
    slice(join(base, disk.hashes[1] + ".part"), 0, 12),
  ]);
  assert.deepEqual(await readResponse(res, 17), expected);
  const missing = await get(origin, path, { headers: { Range: `bytes=${disk.byteLength}-` } });
  assert.equal(missing.status, 416);
  assert.equal(missing.headers.get("content-range"), `bytes */${disk.byteLength}`);
  await missing.body?.cancel();
}
