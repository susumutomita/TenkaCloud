import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { loadArm64PracticePayload } from "./arm64-practice-payload.mjs";

globalThis.location = new URL("https://example.test/keep-it-cold/");
const pinnedURL = new URL("verified/arm64-assets.json", location);
const digest = (value) => createHash("sha256").update(value).digest("hex");

function stage({ corrupt = false, badRef = false, long = false, format = 2, legacyAsset = false } = {}) {
  const manifest = { format, files: {} };
  const assets = new Map();
  for (const name of ["simulator", "guest-seed", "console-op", "starter-controller.py",
      legacyAsset ? "aws-dist.tar.gz" : "zip-arm64", "arm64-provision-repair-profile.sh", "arm64-practice-aws-config"]) {
    const bytes = Buffer.from(name, "utf-8");
    const sha256 = digest(bytes);
    const consoleOp = name === "console-op";
    manifest.files[name] = { bytes: bytes.length, sha256, parts: [consoleOp && badRef ? "../../secret" : sha256] };
    let served = bytes;
    if (consoleOp && corrupt) served = Buffer.alloc(bytes.length);
    else if (consoleOp && long) served = Buffer.concat([bytes, bytes]);
    assets.set(new URL("parts/" + sha256 + ".bin", pinnedURL).href, served);
  }
  const serialized = Buffer.from(JSON.stringify(manifest));
  assets.set(pinnedURL.href, serialized);
  const calls = [];
  return {
    calls,
    expected: { bytes: serialized.length, sha256: digest(serialized) },
    fetchAsset: async (url, init) => {
      calls.push(url.href);
      assert.equal(init.redirect, "error");
      assert.equal(init.credentials, "omit");
      return assets.has(url.href) ? new Response(assets.get(url.href)) : new Response(null, { status: 404 });
    },
  };
}

test("loads exactly the verified manifest and content-addressed parts", async () => {
  const { calls, expected, fetchAsset } = stage();
  const files = await loadArm64PracticePayload(pinnedURL, expected, { fetchAsset });
  assert.deepEqual(Object.keys(files), ["simulator", "guest-seed", "console-op", "starter-controller.py",
      "zip-arm64", "arm64-provision-repair-profile.sh", "arm64-practice-aws-config"]);
  assert.equal(new TextDecoder().decode(files["console-op"]), "console-op");
  assert.equal(calls.length, 8);
});

test("rejects the old payload schema or an installer entry before downloading any part", async () => {
  for (const options of [{ format: 1 }, { legacyAsset: true }]) {
    const fixture = stage(options);
    await assert.rejects(loadArm64PracticePayload(pinnedURL, fixture.expected, fixture), /manifest|descriptor/);
    assert.deepEqual(fixture.calls, [pinnedURL.href]);
  }
});

test("rejects a non-pinned manifest and arbitrary part names before any part fetch", async () => {
  const valid = stage();
  await assert.rejects(loadArm64PracticePayload(pinnedURL, { ...valid.expected, sha256: "0".repeat(64) }, valid), /integrity/);
  assert.deepEqual(valid.calls, [pinnedURL.href]);
  const invalid = stage({ badRef: true });
  await assert.rejects(loadArm64PracticePayload(pinnedURL, invalid.expected, invalid), /descriptor/);
  assert.deepEqual(invalid.calls, [pinnedURL.href]);
});

test("rejects corrupt and oversized part bytes", async () => {
  for (const options of [{ corrupt: true }, { long: true }]) {
    const fixture = stage(options);
    await assert.rejects(loadArm64PracticePayload(pinnedURL, fixture.expected, fixture), /integrity|exceeded/);
  }
});

test("does not request assets from other origins or an aborted attempt", async () => {
  const fixture = stage();
  const cancel = new AbortController();
  cancel.abort();
  await assert.rejects(loadArm64PracticePayload(pinnedURL, fixture.expected, { ...fixture, signal: cancel.signal }), { name: "AbortError" });
  await assert.rejects(loadArm64PracticePayload("https://other.test/arm64-assets.json", fixture.expected, fixture), /same-origin/);
  assert.deepEqual(fixture.calls, []);
});
