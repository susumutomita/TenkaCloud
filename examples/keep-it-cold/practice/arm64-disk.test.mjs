import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { createVerifiedArm64Disk } from "./arm64-disk.mjs";

const origin = "https://practice.example";
const digest = (data) => createHash("sha256").update(data).digest("hex");

test("reads across hashed static parts without Range and never mutates the cached bytes", async () => {
  const first = new Uint8Array(4 * 1024 * 1024).fill(9);
  const second = new Uint8Array([17, 23]);
  const hashes = [digest(first), digest(second)];
  const urls = [];
  const disk = createVerifiedArm64Disk({ byteLength: first.length + 2, hashes }, origin, {
    fetchAsset(url, init) {
      urls.push(url.href);
      assert.equal(init.credentials, "omit");
      assert.equal(init.redirect, "error");
      assert.equal(init.headers, undefined);
      return Promise.resolve(new Response(url.pathname.includes(hashes[0]) ? first : second));
    },
  });
  const read = await disk.read(first.length - 1, 3);
  assert.deepEqual([...read], [9, 17, 23]);
  read[1] = 0;
  assert.deepEqual([...(await disk.read(first.length, 2))], [17, 23]);
  assert.deepEqual(urls, hashes.map(hash => origin + "/keep-it-cold/arm64-parts/" + hash + ".part"));
  await assert.rejects(() => disk.read(disk.size - 1, 2), RangeError);
});

test("fails closed on content mismatch and can retry a genuinely recovered part", async () => {
  const data = new Uint8Array([2, 24]);
  let attempts = 0;
  const disk = createVerifiedArm64Disk({ byteLength: data.length, hashes: [digest(data)] }, origin, {
    fetchAsset() {
      attempts += 1;
      return Promise.resolve(new Response(attempts === 1 ? new Uint8Array([3, 24]) : data));
    },
  });
  await assert.rejects(() => disk.read(0, 2), /failed integrity/);
  assert.deepEqual([...(await disk.read(0, 2))], [2, 24]);
});

test("rejects truncated parts, bad manifests, and aborts before a request", async () => {
  const manifest = { byteLength: 1, hashes: [digest(new Uint8Array([8]))] };
  assert.throws(() => createVerifiedArm64Disk({ byteLength: 1, hashes: [null] }, origin), TypeError);
  assert.throws(() => createVerifiedArm64Disk(manifest, origin + "/redirect"), TypeError);
  const fetchAsset = () => Promise.resolve(new Response(""));
  await assert.rejects(() => createVerifiedArm64Disk(manifest, origin, { fetchAsset }).read(0, 1), /Truncated/);
  const signal = AbortSignal.abort();
  await assert.rejects(() => createVerifiedArm64Disk(manifest, origin, { signal, fetchAsset }).read(0, 1), { name: "AbortError" });
});
