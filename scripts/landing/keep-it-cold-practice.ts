import { createHash } from "node:crypto";
import { existsSync, lstatSync, readFileSync, realpathSync } from "node:fs";
import { join, resolve } from "node:path";

// Only modules mounted by the shared game may ship. QA entry pages are excluded.
export const practiceFiles = [
  "shared-practice.mjs",
  "shared-mounts.mjs",
  "serial-display.mjs",
  "parity.mjs",
  "console-ui.js",
  "console-ui.css",
  "console-ui.js.LEGAL.txt",
  "console-ui.css.LEGAL.txt",
  "console-contract.mjs",
  "console-mailbox.mjs",
  "recovery-runtime.mjs",
  "recovery-worker.mjs",
  "buildroot-bzimage68.bin",
  "v86.wasm",
  "libv86.mjs",
  "seabios.bin",
  "vgabios.bin",
  "simulator-386.gz",
  "guest-health",
  "guest-seed",
  "starter-controller.py",
  "console-op-386",
  "python-files.json.gz",
  "python.wasm.gz",
  "PYTHON-NOTICES.txt",
  "package/LICENSE-APACHE",
  "package/LICENSE-MIT",
  "package/dist/debug.js",
  "package/dist/fd.js",
  "package/dist/fs_mem.js",
  "package/dist/fs_opfs.js",
  "package/dist/index.js",
  "package/dist/strace.js",
  "package/dist/wasi.js",
  "package/dist/wasi_defs.js",
  "THIRD_PARTY_NOTICES.txt",
] as const;
const maxAssetBytes = 25 * 1024 * 1024;
const maxPackBytes = 96 * 1024 * 1024;
const maxManifestBytes = 16 * 1024;
const sha256 = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

function readRegular(directory: string, name: string, max: number): Buffer {
  const path = join(directory, name);
  const info = lstatSync(path);
  if (!info.isFile() || info.size < 1 || info.size > max || realpathSync(path) !== path) {
    throw new Error(`Keep It Cold practice file is not an in-pack regular asset: ${name}`);
  }
  const result = readFileSync(path);
  if (result.length !== info.size)
    throw new Error(`Practice asset changed during staging: ${name}`);
  return result;
}

export function readPracticePack(dir: string) {
  if (!existsSync(dir)) return null;
  const directory = resolve(dir);
  if (realpathSync(directory) !== directory) throw new Error("Practice pack must not use symlinks");
  const manifest: unknown = JSON.parse(
    readRegular(directory, "manifest.json", maxManifestBytes).toString("utf8"),
  );
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    throw new Error("Practice pack requires a hash manifest");
  }
  const hashes = manifest as Record<string, unknown>;
  if (
    Object.keys(hashes).length !== practiceFiles.length ||
    !practiceFiles.every((name) => typeof hashes[name] === "string")
  ) {
    throw new Error("Practice pack manifest must pin exactly the supported files");
  }
  let total = 0;
  const entries = practiceFiles.map((name) => {
    const bytes = readRegular(directory, name, maxAssetBytes);
    total += bytes.length;
    if (total > maxPackBytes || hashes[name] !== sha256(bytes)) {
      throw new Error(`Practice pack failed size or integrity check: ${name}`);
    }
    return [name, bytes] as const;
  });
  return fingerprintPracticeFiles(entries);
}

// Use the checked-in, unbundled first-party startup module with the verified
// native artifacts. Cache keys cover precisely the bytes served.
function fingerprintPracticeFiles(entries: readonly (readonly [string, Buffer])[]) {
  const fingerprint = createHash("sha256");
  for (const [name, bytes] of entries) fingerprint.update(`${name}: ${sha256(bytes)}\n`);
  return { entries, id: fingerprint.digest("hex").slice(0, 20) };
}

export const workspaceConsoleFiles = [
  "guest-seed",
  "starter-controller.py",
  "console-op-386",
  "console-contract.mjs",
  "console-ui.js",
  "console-ui.css",
  "console-ui.js.LEGAL.txt",
  "console-ui.css.LEGAL.txt",
  "console-integration-source.tar.gz",
] as const;

export function readWorkspaceConsole(directory: string) {
  const root = resolve(directory);
  if (realpathSync(root) !== root) throw new Error("Console workspace cannot use symlinks");
  return workspaceConsoleFiles.map(
    (name) => [name, readRegular(root, name, maxAssetBytes)] as const,
  );
}

export function withPracticeLauncher(
  pack: NonNullable<ReturnType<typeof readPracticePack>>,
  modules: ReadonlyMap<string, Buffer>,
  workspace: ReturnType<typeof readWorkspaceConsole> = [],
) {
  const allowed = new Set([
    "shared-practice.mjs",
    "console-mailbox.mjs",
    "parity.mjs",
    "recovery-runtime.mjs",
    "recovery-worker.mjs",
    "shared-mounts.mjs",
    "serial-display.mjs",
    "xterm.mjs",
    "xterm.css",
    "xterm-fit.mjs",
    "xterm.LICENSE.txt",
    "xterm-fit.LICENSE.txt",
  ]);
  if (
    modules.size !== allowed.size ||
    Array.from(modules).some(
      ([name, bytes]) => !allowed.has(name) || bytes.length < 1 || bytes.length > maxAssetBytes,
    )
  ) {
    throw new Error("Keep It Cold terminal assets are invalid");
  }
  const publish = new Map([...modules, ...workspace]);
  const packed = new Set(pack.entries.map(([name]) => name));
  const entries = [
    ...pack.entries.map(([name, bytes]) => [name, publish.get(name) ?? bytes] as const),
    ...Array.from(publish).filter(([name]) => !packed.has(name)),
  ];
  if (entries.reduce((total, [, bytes]) => total + bytes.length, 0) > maxPackBytes) {
    throw new Error("Keep It Cold practice launch pack exceeds the total size limit");
  }
  return fingerprintPracticeFiles(entries);
}
