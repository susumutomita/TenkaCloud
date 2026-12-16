import assert from "node:assert/strict";
import test from "node:test";
import { serveArm64Disk } from "./arm64-disk-response.mjs";

const url = "https://practice.example/immutable/root.erofs";

function fixture() {
  const bytes = Uint8Array.of(8, 16, 32, 64);
  const calls = [];
  const disk = { size: bytes.length, read(offset, length) { calls.push([offset, length]); return bytes.slice(offset, offset + length); } };
  return { calls, disk };
}
test("serves exactly the requested bytes with a valid range header", async () => {
  const { calls, disk } = fixture();
  const response = serveArm64Disk(new Request(url, { headers: { Range: "bytes=1-29" } }), disk);
  assert.equal(response.status, 206);
  assert.equal(response.headers.get("Content-Range"), "bytes 1-3/4");
  assert.equal(response.headers.get("Content-Length"), "3");
  assert.deepEqual([...new Uint8Array(await response.arrayBuffer())], [16, 32, 64]);
  assert.deepEqual(calls, [[1, 3]]);
});
test("HEAD, unsupported methods, and invalid ranges never read the disk", () => {
  const { calls, disk } = fixture();
  assert.equal(serveArm64Disk(new Request(url, { method: "HEAD" }), disk).headers.get("Content-Length"), "4");
  assert.equal(serveArm64Disk(new Request(url, { method: "POST" }), disk).status, 405);
  for (const range of ["bytes=1-0", "bytes=9-", "bytes=1-2,3-4", "bytes=0-9007199254740992"]) {
    const rejected = serveArm64Disk(new Request(url, { headers: { Range: range } }), disk);
    assert.equal(rejected.status, 416);
    assert.equal(rejected.headers.get("Content-Range"), "bytes */4");
  }
  assert.deepEqual(calls, []);
});
test("an open range works and a corrupt stream errors rather than emitting a partial success", async () => {
  const { disk } = fixture();
  const open = serveArm64Disk(new Request(url, { headers: { Range: "bytes=2-" } }), disk);
  assert.deepEqual([...new Uint8Array(await open.arrayBuffer())], [32, 64]);
  const corrupt = serveArm64Disk(new Request(url), { size: 2, read: () => Uint8Array.of(0) });
  await assert.rejects(() => corrupt.arrayBuffer(), /wrong length/);
});
