import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { lstat, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { loadArm64PracticePayload } from "../../examples/keep-it-cold/practice/arm64-practice-payload.mjs";
import { packArm64PracticePayload } from "./pack-arm64-practice-payload.mjs";
const pin = (bytes) => createHash("sha256").update(bytes).digest("hex");
globalThis.location = new URL("https://example.test/keep-it-cold/");

async function setup(t) {
  const root = await mkdtemp(join(tmpdir(), "tenka-arm64-payload-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const inputs = {};
  for (const name of ["simulator", "guest-seed", "console-op", "starter-controller.py",
      "zip-arm64", "arm64-provision-repair-profile.sh", "arm64-practice-aws-config"]) {
    const bytes = name === "simulator" ? Buffer.alloc(4 * 1024 * 1024 + 19, 0x8f) : Buffer.from(name);
    const file = join(root, name);
    await writeFile(file, bytes);
    inputs[name] = { path: file, sha256: pin(bytes) };
  }
  return { inputs, destination: join(root, "staged") };
}

test("installs all bytes using the same content-addressed contract as the browser loader", async (t) => {
  const { inputs, destination } = await setup(t);
  const manifestPin = await packArm64PracticePayload(inputs, destination);
  const manifest = JSON.parse(await readFile(join(destination, "arm64-assets.json"), "utf8"));
  assert.equal(manifest.format, 2);
  assert.equal(Object.keys(manifest.files).length, 7);
  assert.equal(Object.hasOwn(manifest.files, "aws-dist.tar.gz"), false);
  const result = await loadArm64PracticePayload("/keep-it-cold/arm64-assets.json", manifestPin, {
    async fetchAsset(url) {
      assert.equal(url.origin, location.origin);
      const localPath = url.pathname.slice("/keep-it-cold/".length);
      return new Response(await readFile(join(destination, localPath)));
    },
  });
  for (const [name, bytes] of Object.entries(result)) assert.equal(pin(bytes), inputs[name].sha256);
  await assert.rejects(packArm64PracticePayload(inputs, destination), /must be new/);
});

test("does not package a stale Amazon installer", async (t) => {
  const { inputs, destination } = await setup(t);
  inputs["aws-dist.tar.gz"] = inputs["zip-arm64"];
  await assert.rejects(packArm64PracticePayload(inputs, destination), /All required ARM64 payload files/);
  await assert.rejects(lstat(destination), { code: "ENOENT" });
});

test("a mismatched source pin produces no publishable pack", async (t) => {
  const { inputs, destination } = await setup(t);
  inputs["console-op"].sha256 = "0".repeat(64);
  await assert.rejects(packArm64PracticePayload(inputs, destination), /independently pinned/);
  await assert.rejects(lstat(destination), { code: "ENOENT" });
});
