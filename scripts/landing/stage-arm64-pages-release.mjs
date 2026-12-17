import { arm64PayloadFileLimits, arm64PayloadPartBytes } from "../../examples/keep-it-cold/practice/arm64-practice-payload.mjs";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, opendirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const MiB = 1024 * 1024;
const assetLimit = 25 * MiB;
const runtimeLimit = 512 * MiB;
const sourceLimit = 1024 * MiB;
const maxReleaseFiles = 1400;
const payloadManifest = "runtime/arm64-assets.json";
const diskManifest = "disk/arm64-disk-manifest.json";
const releaseManifest = "release-manifest.json";
const releaseManifestLimit = 192 * 1024;
const manifestLimits = new Map([
  [payloadManifest, 32 * 1024], // arm64-practice-payload.mjs
  [diskManifest, 24 * 1024], // functions/keep-it-cold/arm64-image.js
  [releaseManifest, releaseManifestLimit],
]);

function accountBytes(totals, path, length) {
  const scope = path.startsWith("sources/") ? "sources" : "runtime";
  totals[scope] += length;
  if (totals[scope] > (scope === "sources" ? sourceLimit : runtimeLimit)) {
    throw new Error("ARM64 " + scope + " files exceed their byte budget");
  }
}

function checkedReader(root, checksums) {
  return {
    get(path) {
      if (!checksums.has(path)) return undefined;
      const bytes = regular(root, path);
      if (hash(bytes) !== checksums.get(path)) {
        throw new Error("ARM64 release file integrity check failed: " + path);
      }
      return bytes;
    },
  };
}
const hashPattern = /^[a-f0-9]{64}$/;
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
// Pin the complete known file set for the deployed browser runtime. An
// archive containing an entry point but missing one of its modules is not a
// usable Pages release even if every file it did contain matches a digest.
export const requiredArm64PagesFiles = Object.freeze([
  ...[
    "arm64-practice.mjs", "arm64-practice-cli.mjs", "arm64-practice-entry.mjs",
    "arm64-practice-payload.mjs", "arm64-practice-runtime.mjs", "arm64-practice-workspace.mjs",
    "arm64-game.mjs", "arm64-exercise-bootstrap.mjs", "arm64-terminal-view.mjs",
    "arm64-readback.mjs", "arm64-recovery-runner.mjs", "arm64-console.html",
    "arm64-console-entry.mjs", "arm64-console-frame.mjs", "arm64-console-lifecycle.mjs",
    "arm64-console-logs-request.mjs", "arm64-console-iam-request.mjs", "arm64-console-lambda-request.mjs", "arm64-console-session.mjs", "arm64-console-transport.mjs",
    "arm64-assets.json", "runtime-pin.mjs", "parity.mjs", "shared-mounts.mjs",
    "embedded-console.js", "embedded-console.css",
    "embedded-console.js.LEGAL.txt", "embedded-console.css.LEGAL.txt",
    "xterm.mjs", "xterm.css", "xterm.LICENSE.txt", "addon-fit.mjs", "addon-fit.LICENSE.txt",
    "CONSOLE-NOTICES.txt", "THIRD-PARTY-NOTICES.txt", "PYTHON-NOTICES.txt",
    "AWS-CLI-THIRD-PARTY-LICENSES.txt", "INFO-ZIP-COPYRIGHT.txt",
    "recovery-runtime.mjs", "recovery-worker.mjs", "python.wasm.gz", "python-files.json.gz",
    "sdk/web.mjs", "sdk/unkernel.wasm", "sdk/kwvk-naga.wasm", "sdk/virgl.mjs", "sdk/virgl.wasm",
    ...["client", "core", "rolldown-runtime", "vk-host", "vk-shader"].map(name => `sdk/_chunks/${name}.mjs`),
    "package/LICENSE-APACHE", "package/LICENSE-MIT",
    ...["debug", "fd", "fs_mem", "fs_opfs", "index", "strace", "wasi", "wasi_defs"].map(name => `package/dist/${name}.js`),
  ].map(name => "runtime/" + name),
  "disk/arm64-disk-manifest.json",
  "sources/manifest.json",
]);
const required = new Set(requiredArm64PagesFiles);
const optionalRuntimeFiles = new Set([
  "runtime/xterm-fit.mjs",
  "runtime/xterm-fit.LICENSE.txt",
  "runtime/bundle-digests.json",
  "runtime/bundle-inputs.json",
  "runtime/console-packages.json",
]);
const allowed = (path) => required.has(path) || optionalRuntimeFiles.has(path) ||
  /^runtime\/sdk\/(?:_chunks\/)?[\w-][\w.-]*\.(?:mjs|js|wasm|json|bin|txt)$/.test(path) ||
  /^runtime\/package\/(?:LICENSE-(?:APACHE|MIT)|dist\/[a-z_]+\.js)$/.test(path) ||
  /^runtime\/(?:runtime\/)?parts\/[a-f0-9]{64}\.bin$/.test(path) ||
  /^disk\/arm64-parts\/[a-f0-9]{64}\.part$/.test(path) ||
  /^sources\/[a-z0-9-]+\.part-\d+$/.test(path);

function compareNames(a, b) {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

function regular(root, path) {
  const file = join(root, path);
  const info = lstatSync(file);
  if (!info.isFile() || info.size < 1 || realpathSync(file) !== file) {
    throw new Error("Invalid ARM64 release file: " + path);
  }
  const limit = manifestLimits.get(path) ?? assetLimit;
  if (info.size > limit) throw new Error(`ARM64 release file exceeds its ${limit}-byte limit: ${path}`);
  const bytes = readFileSync(file);
  if (bytes.length !== info.size) throw new Error("ARM64 release file changed: " + path);
  return bytes;
}

function walkReleaseFiles(root, visitFile) {
  // Walk incrementally: every branch must end in an accepted file and both
  // callers bound the file count. The depth limit bounds open directories too.
  function walk(path, depth) {
    const directory = opendirSync(join(root, path));
    try {
      let entry = directory.readSync();
      if (!entry && path) throw new Error("Empty ARM64 release directory: " + path);
      for (; entry; entry = directory.readSync()) {
        const child = path ? path + "/" + entry.name : entry.name;
        if (entry.isSymbolicLink()) throw new Error("ARM64 release cannot contain symlinks");
        if (entry.isDirectory()) {
          if (depth >= 5) throw new Error("Unexpected ARM64 release nesting");
          walk(child, depth + 1);
        } else {
          if (!entry.isFile()) throw new Error("Unsupported ARM64 release path: " + child);
          visitFile(child);
        }
      }
    } finally {
      directory.closeSync();
    }
  }
  walk("", 0);
}

function digestParts(entries, hashes, pathOf, expectedBytes, partSize, whole) {
  if (!Array.isArray(hashes) || hashes.length !== Math.ceil(expectedBytes / partSize)) return false;
  const checksum = createHash("sha256");
  let remaining = expectedBytes;
  for (const part of hashes) {
    if (!hashPattern.test(part ?? "")) return false;
    const bytes = entries.get(pathOf(part));
    const expected = Math.min(remaining, partSize);
    if (!bytes || bytes.length !== expected || hash(bytes) !== part) return false;
    checksum.update(bytes);
    remaining -= expected;
  }
  return whole === undefined || checksum.digest("hex") === whole;
}

function readPinnedPayload(entries) {
  const bytes = entries.get(payloadManifest);
  const pin = { bytes: bytes.length, sha256: hash(bytes) };
  const expected = Buffer.from("export const manifestPin = " + JSON.stringify(pin) + ";\n");
  if (!expected.equals(entries.get("runtime/runtime-pin.mjs"))) {
    throw new Error("ARM64 runtime pin does not match the payload manifest");
  }
  return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
}

function validatePackage(entries) {
  const JSONFile = path => JSON.parse(entries.get(path).toString("utf8"));
  const payload = readPinnedPayload(entries);
  const names = Object.keys(arm64PayloadFileLimits);
  if (payload?.format !== 1 || !payload.files || Object.keys(payload.files).length !== names.length) {
    throw new Error("Invalid ARM64 browser payload manifest");
  }
  for (const name of names) {
    const file = payload.files[name];
    if (!file || !Number.isSafeInteger(file.bytes) || file.bytes < 1 || file.bytes > arm64PayloadFileLimits[name] ||
      !hashPattern.test(file.sha256 ?? "") ||
      !digestParts(entries, file.parts, part => "runtime/parts/" + part + ".bin", file.bytes, arm64PayloadPartBytes, file.sha256)) {
      throw new Error("Incomplete ARM64 browser payload: " + name);
    }
  }
  const disk = JSONFile(diskManifest);
  if (!Number.isSafeInteger(disk?.byteLength) || disk.byteLength < 1 || disk.byteLength > 1024 * MiB ||
    !digestParts(entries, disk.hashes, part => "disk/arm64-parts/" + part + ".part", disk.byteLength, 4 * MiB)) {
    throw new Error("Incomplete ARM64 disk image");
  }
  const sources = JSONFile("sources/manifest.json");
  if (sources?.format !== 1 || !hashPattern.test(sources.archiveSha256 ?? "") || !Array.isArray(sources.parts) || !sources.parts.length ||
    sources.parts.length > 128) throw new Error("Invalid ARM64 corresponding source manifest");
  const archive = createHash("sha256");
  const filenames = new Set();
  for (const component of sources.parts) {
    if (!/^source\.part-\d{3}$/.test(component?.file ?? "") || filenames.has(component.file)) {
      throw new Error("Invalid ARM64 corresponding source part");
    }
    const bytes = entries.get("sources/" + component.file);
    if (!bytes || hash(bytes) !== component.sha256) throw new Error("Missing ARM64 corresponding source part");
    filenames.add(component.file);
    archive.update(bytes);
  }
  if (archive.digest("hex") !== sources.archiveSha256) throw new Error("ARM64 corresponding source checksum mismatch");
}

export function createArm64PagesManifest(input) {
  const root = resolve(input);
  if (realpathSync(root) !== root) throw new Error("ARM64 release directory cannot be a symlink");
  const entries = new Map();
  const totals = { runtime: 0, sources: 0 };
  walkReleaseFiles(root, (path) => {
    if (!allowed(path) || entries.size >= maxReleaseFiles) {
      throw new Error("Unsupported ARM64 release path: " + path);
    }
    const bytes = regular(root, path);
    accountBytes(totals, path, bytes.length);
    entries.set(path, hash(bytes));
  });
  for (const name of required) {
    if (!entries.has(name)) throw new Error("Missing ARM64 release file: " + name);
  }
  validatePackage(checkedReader(root, entries));
  const files = Object.fromEntries([...entries.entries()].sort(([a], [b]) => compareNames(a, b)));
  const manifest = Buffer.from(JSON.stringify({ format: 1, runtime: "arm64", files }) + "\n");
  if (manifest.byteLength > releaseManifestLimit) throw new Error("ARM64 release manifest exceeds the byte limit");
  const pin = hash(manifest);
  writeFileSync(join(root, releaseManifest), manifest, { flag: "wx" });
  return { sha256: pin, files: entries.size };
}

export function readArm64PagesRelease(input, pin) {
  if (!hashPattern.test(pin ?? "")) throw new Error("An independent ARM64 release digest is required");
  const root = resolve(input);
  if (realpathSync(root) !== root) throw new Error("ARM64 release directory cannot be a symlink");
  const manifestBytes = regular(root, releaseManifest);
  if (hash(manifestBytes) !== pin) throw new Error("ARM64 release manifest integrity check failed");
  const manifest = JSON.parse(manifestBytes.toString("utf8"));
  if (manifest?.format !== 1 || manifest.runtime !== "arm64" || !manifest.files ||
      typeof manifest.files !== "object" || Array.isArray(manifest.files)) {
    throw new Error("Invalid ARM64 release manifest");
  }
  const paths = Object.keys(manifest.files);
  if (paths.length > maxReleaseFiles || [...required].some(path => !Object.hasOwn(manifest.files, path)) ||
      !paths.some(path => /^runtime\/(?:runtime\/)?parts\//.test(path)) || !paths.some(path => path.startsWith("disk/arm64-parts/")) ||
      !paths.some(path => path.startsWith("sources/") && path !== "sources/manifest.json")) {
    throw new Error("Incomplete ARM64 release pack");
  }
  for (const path of paths) {
    if (!allowed(path) || !hashPattern.test(manifest.files[path] ?? "")) {
      throw new Error("Unsupported ARM64 release path: " + path);
    }
  }
  const unseen = new Set(paths);
  walkReleaseFiles(root, (path) => {
    if (path !== releaseManifest && !unseen.delete(path)) {
      throw new Error("Unlisted ARM64 release file: " + path);
    }
  });
  if (unseen.size) throw new Error("Missing ARM64 release file: " + unseen.values().next().value);
  const totals = { runtime: 0, sources: 0 };
  const entries = [];
  for (const path of paths.sort()) {
    const bytes = regular(root, path);
    accountBytes(totals, path, bytes.length);
    if (hash(bytes) !== manifest.files[path]) {
      throw new Error("ARM64 release file integrity check failed: " + path);
    }
    entries.push([path, manifest.files[path]]);
  }
  const reader = checkedReader(root, new Map(entries));
  validatePackage(reader);
  return { path: "practice/arm64-" + pin.slice(0, 20), entries, reader };
}

export function stageArm64PagesRelease(destination, release) {
  for (const [name] of release.entries) {
    const bytes = release.reader.get(name);
    const [scope, ...parts] = name.split("/");
    let mapped = join(...parts);
    if (scope === "runtime") mapped = join(release.path, mapped);
    else if (scope === "sources") mapped = join("sources/arm64", mapped);
    const target = join(destination, mapped);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, bytes);
  }
  return {
    practiceHref: "./" + release.path + "/",
    practiceEntry: "arm64-practice.mjs",
  };
}

const pagesRules = `/keep-it-cold
  Cross-Origin-Opener-Policy: same-origin
  Cross-Origin-Embedder-Policy: require-corp
/keep-it-cold/*
  Cross-Origin-Opener-Policy: same-origin
  Cross-Origin-Embedder-Policy: require-corp
`;

export function addArm64IsolationHeaders(existing = "") {
  if (existing.includes(pagesRules)) return existing;
  if (/^\/keep-it-cold(?:\/|$)/m.test(existing)) throw new Error("Conflicting Keep It Cold isolation headers");
  return existing ? existing.trimEnd() + "\n\n" + pagesRules : pagesRules;
}
