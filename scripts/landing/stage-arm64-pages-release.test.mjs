import {arm64PayloadFileLimits} from "../../examples/keep-it-cold/practice/arm64-practice-payload.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { writePracticeSources } from "./keep-it-cold-release.ts";
import { addArm64IsolationHeaders, readArm64PagesRelease, stageArm64PagesRelease, createArm64PagesManifest, requiredArm64PagesFiles } from "./stage-arm64-pages-release.mjs";
const hash = (data) => createHash("sha256").update(data).digest("hex");
const payloadManifest = "runtime/arm64-assets.json";
const diskManifest = "disk/arm64-disk-manifest.json";
const sourceManifest = "sources/manifest.json";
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

function temporary(t) {
  const root = mkdtempSync(join(tmpdir(), "cold-pages-stage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

function fixture(t, extra) {
  const root = temporary(t);
  const payload = "safe test bytes";
  const part = hash(payload);
  const bytes = Buffer.byteLength(payload);
  const files = Object.fromEntries(Object.keys(arm64PayloadFileLimits)
    .map(key => [key, { bytes, sha256: part, parts: [part] }]));
  const payloadContents = JSON.stringify({ format: 2, files }) + "\n";
  const sourceFiles = new Map([
    ["sources/source.part-000", "first source segment"],
    ["sources/source.part-001", "second source segment"],
  ]);
  const names = [
    ...requiredArm64PagesFiles, ...sourceFiles.keys(),
    `runtime/parts/${part}.bin`, `disk/arm64-parts/${part}.part`,
  ];
  const manifest = { format: 1, runtime: "arm64", files: {} };
  for (const name of names) {
    const path = join(root, name);
    mkdirSync(dirname(path), { recursive: true });
    let content = name;
    if (name.endsWith(".bin") || name.endsWith(".part")) content = payload;
    if (sourceFiles.has(name)) content = sourceFiles.get(name);
    if (name === diskManifest) content = JSON.stringify({ byteLength: bytes, hashes: [part] });
    if (name === payloadManifest) content = payloadContents;
    if (name === pinModule) content = runtimePin(payloadContents);
    if (name === sourceManifest) content = JSON.stringify({
      format: 1,
      archiveSha256: hash([...sourceFiles.values()].join("")),
      parts: Array.from(sourceFiles, ([file, bytes]) => ({ file: file.slice("sources/".length), sha256: hash(bytes) })),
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
  const destination = temporary(t);
  const config = stageArm64PagesRelease(destination, known);
  assert.equal(config.practiceEntry, "arm64-practice.mjs");
  assert.equal(readFileSync(join(destination, config.practiceHref, config.practiceEntry), "utf8"), "runtime/arm64-practice.mjs");
  assert.ok(JSON.parse(readFileSync(join(destination, "arm64-disk-manifest.json"), "utf8")).byteLength > 0);
  assert.equal(JSON.parse(readFileSync(join(destination, "sources/arm64/manifest.json"), "utf8")).parts.length, 2);
});

test("links the ARM64 downloads from the existing source index and reconstructs their verified archive", (t) => {
  const { root, pin } = fixture(t);
  const destination = temporary(t);
  const legacyDirectory = join(destination, "sources");
  const legacyFile = "corresponding-sources.part-00";
  const legacyBytes = Buffer.from("fallback sources");
  const legacyHash = hash(legacyBytes);
  const legacy = {
    sha256: legacyHash,
    parts: [{ name: legacyFile, bytes: legacyBytes }],
    entries: Buffer.from(`${legacyHash}  ${legacyFile}\n`),
    archive: Buffer.from(`${legacyHash}  corresponding-sources.tar.gz\n`),
  };
  const index = () => readFileSync(join(legacyDirectory, "index.html"), "utf8");
  writePracticeSources(legacyDirectory, legacy);
  assert.doesNotMatch(index(), /href="\.\/arm64\/"/);
  writePracticeSources(legacyDirectory, legacy, undefined, { arm64: true });
  stageArm64PagesRelease(destination, readArm64PagesRelease(root, pin));
  assert.match(index(), /href="\.\/arm64\/">64 ビット版/);
  assert.ok(index().includes(`href="${legacyFile}"`));
  assert.deepEqual(readFileSync(join(legacyDirectory, legacyFile)), legacyBytes);

  const arm64 = join(legacyDirectory, "arm64");
  const html = readFileSync(join(arm64, "index.html"), "utf8");
  const manifest = JSON.parse(readFileSync(join(arm64, "manifest.json"), "utf8"));
  const names = [...html.matchAll(/<li><a href="([^"]+)" download/g)].map(match => match[1]);
  assert.deepEqual(names, ["source.part-000", "source.part-001"]);
  const licenses = [...html.matchAll(/href="(\.\.\/\.\.\/practice\/[^"]+)"/g)].map(match => match[1]);
  for (const name of ["LICENSE", "LICENSE-MIT", "THIRD-PARTY-NOTICES.txt", "CONSOLE-NOTICES.txt", "PYTHON-NOTICES.txt",
    "DEBIAN-AWSCLI-NOTICE.txt", "INFO-ZIP-COPYRIGHT.txt", "xterm.LICENSE.txt", "package/LICENSE-APACHE"]) {
    assert.ok(licenses.some(link => link.endsWith("/" + name)), name);
  }
  for (const link of licenses) assert.equal("runtime/" + link.split("/").slice(4).join("/"), readFileSync(join(arm64, link), "utf8"));
  assert.match(html, /href="manifest\.json" download/);
  assert.match(html, /cat source\.part-000 source\.part-001 &gt; corresponding-sources-arm64\.tar\.gz/);
  const data = names.map(file => readFileSync(join(arm64, file)));
  assert.deepEqual(data.map(hash), manifest.parts.map(part => part.sha256));
  assert.equal(hash(Buffer.concat(data)), manifest.archiveSha256);
  assert.equal(readFileSync(join(arm64, "SHA256SUMS.parts"), "utf8"),
    names.map((name, index) => `${hash(data[index])}  ${name}\n`).join(""));
  assert.equal(readFileSync(join(arm64, "SHA256SUMS.archive"), "utf8"),
    `${manifest.archiveSha256}  corresponding-sources-arm64.tar.gz\n`);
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
    "runtime/package/dist/wasi.js", "runtime/embedded-console.js.LEGAL.txt", "runtime/DEBIAN-AWSCLI-NOTICE.txt"]) {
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

test("rejects old ARM64 payloads and retired installer paths even with correct outer pins", (t) => {
  const { root } = fixture(t);
  const old = JSON.parse(readFileSync(join(root, payloadManifest), "utf8"));
  old.format = 1;
  const oldData = JSON.stringify(old);
  const pin = rewritePinnedFiles(root, { [payloadManifest]: oldData, [pinModule]: runtimePin(oldData) });
  assert.throws(() => readArm64PagesRelease(root, pin), /Invalid ARM64 browser payload manifest/);

  const { root: legacy } = fixture(t);
  const obsolete = rewritePinnedFiles(legacy, { "runtime/AWS-CLI-THIRD-PARTY-LICENSES.txt": "obsolete" });
  assert.throws(() => readArm64PagesRelease(legacy, obsolete), /Unsupported ARM64 release path/);
  rmSync(join(legacy, releaseManifest));
  assert.throws(() => createArm64PagesManifest(legacy), /Unsupported ARM64 release path/);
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

test("refuses duplicated or reordered source parts even when the archive checksum matches", (t) => {
  for (const order of [[0, 0], [1, 0]]) {
    const { root } = fixture(t);
    const manifest = JSON.parse(readFileSync(join(root, sourceManifest), "utf8"));
    manifest.parts = order.map(index => manifest.parts[index]);
    manifest.archiveSha256 = hash(Buffer.concat(manifest.parts.map(part =>
      readFileSync(join(root, "sources", part.file)))));
    const pin = rewritePinnedFiles(root, { [sourceManifest]: JSON.stringify(manifest) });
    assert.throws(() => readArm64PagesRelease(root, pin), /source parts must be consecutive and in order/);
    rmSync(join(root, releaseManifest));
    assert.throws(() => createArm64PagesManifest(root), /source parts must be consecutive and in order/);
  }
});

test("does not distribute unreferenced runtime, disk or source parts even if listed in the outer manifest", (t) => {
  const data = "unreferenced package part";
  for (const name of ["sources/source.part-002", `disk/arm64-parts/${hash(data)}.part`, `runtime/parts/${hash(data)}.bin`]) {
    const { root } = fixture(t);
    const pin = rewritePinnedFiles(root, { [name]: data });
    assert.throws(() => readArm64PagesRelease(root, pin), /Unreferenced ARM64 release file/);
    rmSync(join(root, releaseManifest));
    assert.throws(() => createArm64PagesManifest(root), /Unreferenced ARM64 release file/);
  }
});

test("keeps a shared disk chunk that is referenced at more than one offset", (t) => {
  const { root } = fixture(t);
  const manifestPath = join(root, diskManifest);
  const old = JSON.parse(readFileSync(manifestPath, "utf8"));
  rmSync(join(root, `disk/arm64-parts/${old.hashes[0]}.part`));
  rmSync(join(root, releaseManifest));
  const chunk = Buffer.alloc(4 * 1024 * 1024);
  const sha256 = hash(chunk);
  const part = `disk/arm64-parts/${sha256}.part`;
  writeFileSync(join(root, part), chunk);
  writeFileSync(manifestPath, JSON.stringify({ byteLength: chunk.length * 2, hashes: [sha256, sha256] }));
  const pin = createArm64PagesManifest(root).sha256;
  assert.equal(readArm64PagesRelease(root, pin).entries.filter(([name]) => name === part).length, 1);
});
