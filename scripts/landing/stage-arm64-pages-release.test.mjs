import {arm64PayloadFileLimits} from "../../examples/keep-it-cold/practice/arm64-practice-payload.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { addArm64IsolationHeaders, readArm64PagesRelease, stageArm64PagesRelease, createArm64PagesManifest, requiredArm64PagesFiles } from "./stage-arm64-pages-release.mjs";
const hash = (data) => createHash("sha256").update(data).digest("hex");
const payloadManifest = "runtime/arm64-assets.json";
const diskManifest = "disk/arm64-disk-manifest.json";
const pinModule = "runtime/runtime-pin.mjs";
const releaseManifest = "release-manifest.json";
const runtimePin = (data) => `export const manifestPin = {"bytes":${Buffer.byteLength(data)},"sha256":"${hash(data)}"};\n`;

function rewritePinnedFiles(root, replacements) {
  const path = join(root, releaseManifest);
  const manifest = JSON.parse(readFileSync(path, "utf8"));
  for (const [name, bytes] of Object.entries(replacements)) {
    writeFileSync(join(root, name), bytes);
    manifest.files[name] = hash(bytes);
  }
  const text = JSON.stringify(manifest);
  writeFileSync(path, text);
  return hash(text);
}

function fixture(t, extra) {
  const root = mkdtempSync(join(tmpdir(), "cold-pages-stage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const payload = "safe test bytes";
  const part = hash(payload);
  const bytes = Buffer.byteLength(payload);
  const files = Object.fromEntries(Object.keys(arm64PayloadFileLimits)
    .map(key => [key, { bytes, sha256: part, parts: [part] }]));
  const payloadContents = JSON.stringify({ format: 1, files }) + "\n";
  const names = [
    ...requiredArm64PagesFiles, "sources/source.part-000",
    `runtime/parts/${part}.bin`, `disk/arm64-parts/${part}.part`,
  ];
  const manifest = { format: 1, runtime: "arm64", files: {} };
  for (const name of names) {
    const path = join(root, name);
    mkdirSync(dirname(path), { recursive: true });
    let content = name;
    if (name.endsWith(".bin") || name.endsWith(".part") || name === "sources/source.part-000") content = payload;
    if (name === diskManifest) content = JSON.stringify({ byteLength: bytes, hashes: [part] });
    if (name === payloadManifest) content = payloadContents;
    if (name === pinModule) content = runtimePin(payloadContents);
    if (name === "sources/manifest.json") content = JSON.stringify({
      format: 1, archiveSha256: part, parts: [{ file: "source.part-000", sha256: part }],
    });
    writeFileSync(path, content);
    manifest.files[name] = hash(content);
  }
  if (extra) manifest.files[extra] = part;
  const data = JSON.stringify(manifest);
  writeFileSync(join(root, releaseManifest), data);
  return { root, pin: hash(data) };
}

test("stages hashed runtime next to the route's disk metadata and corresponding sources", (t) => {
  const {root, pin} = fixture(t);
  const known = readArm64PagesRelease(root, pin);
  const destination = join(root, "landing");
  const config = stageArm64PagesRelease(destination, known);
  assert.equal(config.practiceEntry, "arm64-practice.mjs");
  assert.equal(readFileSync(join(destination, config.practiceHref, config.practiceEntry), "utf8"), "runtime/arm64-practice.mjs");
  assert.ok(JSON.parse(readFileSync(join(destination, "arm64-disk-manifest.json"), "utf8")).byteLength > 0);
  assert.equal(JSON.parse(readFileSync(join(destination, "sources/arm64/manifest.json"), "utf8")).parts.length, 1);
});

test("rejects incomplete, mutated or fixture-bearing input rather than auto-switching", (t) => {
  const clean = fixture(t);
  assert.throws(() => readArm64PagesRelease(clean.root, "0".repeat(64)), /manifest integrity/);
  writeFileSync(join(clean.root, "runtime/arm64-practice.mjs"), "different");
  assert.throws(() => readArm64PagesRelease(clean.root, clean.pin), /file integrity/);
  const qa = fixture(t, "runtime/repair-fixture.sh");
  assert.throws(() => readArm64PagesRelease(qa.root, qa.pin), /Unsupported/);
});

test("isolates only the Keep It Cold path and refuses duplicate conflicting header rules", () => {
  const original = "/docs/*\n  X-Robots-Tag: noindex\n";
  const result = addArm64IsolationHeaders(original);
  assert.ok(result.startsWith(original));
  assert.equal(addArm64IsolationHeaders(result), result);
  assert.throws(() => addArm64IsolationHeaders("/keep-it-cold/*\n  Cross-Origin-Embedder-Policy: unsafe-none\n"), /Conflicting/);
});

test("generates a durable release identity only for a closed, verified file tree", (t) => {
  const fixtureA = fixture(t);
  const fixtureB = fixture(t);
  for (const candidate of [fixtureA, fixtureB]) rmSync(join(candidate.root, "release-manifest.json"));
  const first = createArm64PagesManifest(fixtureA.root);
  const second = createArm64PagesManifest(fixtureB.root);
  assert.equal(first.sha256, second.sha256);
  assert.deepEqual(first, second);
  assert.equal(readArm64PagesRelease(fixtureA.root, first.sha256).entries.length, first.files);
  assert.throws(() => createArm64PagesManifest(fixtureA.root), /Unsupported.*release-manifest/);
});

test("rechecks source bytes during staging instead of keeping the archive in memory", (t) => {
  const { root, pin } = fixture(t);
  const release = readArm64PagesRelease(root, pin);
  assert.equal(typeof release.entries.find(([name]) => name === "sources/source.part-000")?.[1], "string");
  writeFileSync(join(root, "sources/source.part-000"), "corrupted after validation");
  assert.throws(() => stageArm64PagesRelease(join(root, "landing"), release), /file integrity.*sources/);
});

test("rejects a correctly pinned but incomplete browser runtime", (t) => {
  for (const missing of ["runtime/sdk/_chunks/core.mjs", "runtime/recovery-worker.mjs",
    "runtime/package/dist/wasi.js", "runtime/embedded-console.js.LEGAL.txt"]) {
    const { root } = fixture(t);
    const manifestPath = join(root, "release-manifest.json");
    const manifest = JSON.parse(readFileSync(manifestPath));
    manifest.files = Object.fromEntries(Object.entries(manifest.files).filter(([name]) => name !== missing));
    const text = JSON.stringify(manifest);
    writeFileSync(manifestPath, text);
    assert.throws(() => readArm64PagesRelease(root, hash(text)), /Incomplete ARM64 release pack/);
    rmSync(manifestPath);
    rmSync(join(root, missing));
    assert.throws(() => createArm64PagesManifest(root), /Missing ARM64 release file/);
  }
});

test("requires the byte-for-byte generated pin of the real payload manifest", (t) => {
  for (const mutate of [
    (pin) => pin.replace(/"bytes":\d+/, '"bytes":1'),
    (pin) => pin.replace(/[a-f0-9]{64}/, "0".repeat(64)),
    (pin) => pin + "// The value is unchanged, but this is not the generated module.\n",
  ]) {
    const { root } = fixture(t);
    const expected = runtimePin(readFileSync(join(root, payloadManifest)));
    const pin = rewritePinnedFiles(root, { [pinModule]: mutate(expected) });
    assert.throws(() => readArm64PagesRelease(root, pin), /runtime pin.*payload manifest/);
    rmSync(join(root, releaseManifest));
    assert.throws(() => createArm64PagesManifest(root), /runtime pin.*payload manifest/);
  }
});

test("enforces the browser and disk route manifest byte limits, including at the boundary", (t) => {
  for (const [name, limit] of [[payloadManifest, 32 * 1024], [diskManifest, 24 * 1024]]) {
    const { root } = fixture(t);
    const original = readFileSync(join(root, name), "utf8");
    const pinAt = (size) => {
      const contents = original.padEnd(size, " ");
      return rewritePinnedFiles(root, {
        [name]: contents,
        ...(name === payloadManifest ? { [pinModule]: runtimePin(contents) } : {}),
      });
    };
    assert.doesNotThrow(() => readArm64PagesRelease(root, pinAt(limit)));
    assert.throws(() => readArm64PagesRelease(root, pinAt(limit + 1)), /exceeds.*byte limit/);
    rmSync(join(root, releaseManifest));
    assert.throws(() => createArm64PagesManifest(root), /exceeds.*byte limit/);
  }
});

test("rejects unlisted files even at an otherwise supported path", (t) => {
  const { root, pin } = fixture(t);
  const extra = "runtime/console-packages.json";
  writeFileSync(join(root, extra), "{}");
  assert.throws(() => readArm64PagesRelease(root, pin), /Unlisted ARM64 release file: runtime\/console-packages\.json/);
  rmSync(join(root, releaseManifest));
  const generated = createArm64PagesManifest(root);
  assert.ok(readArm64PagesRelease(root, generated.sha256).entries.some(([name]) => name === extra));
});

test("refuses empty directories, symlinks and excess nesting in either release tree", (t) => {
  const scenarios = [
    [(root) => mkdirSync(join(root, "runtime/sdk/empty")), /Empty ARM64 release directory/],
    [(root) => symlinkSync("sdk", join(root, "runtime/link"), "dir"), /cannot contain symlinks/],
    [(root) => mkdirSync(join(root, "runtime/sdk/a/b/c/d"), { recursive: true }), /Unexpected ARM64 release nesting/],
  ];
  for (const [change, error] of scenarios) {
    const { root, pin } = fixture(t);
    change(root);
    assert.throws(() => readArm64PagesRelease(root, pin), error);
    rmSync(join(root, releaseManifest));
    assert.throws(() => createArm64PagesManifest(root), error);
  }
});
