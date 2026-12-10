import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { practiceFiles } from "../../../../scripts/landing/keep-it-cold-practice";

const dir = process.argv[2];
if (!dir) throw new Error("Usage: bun create-asset-manifest.ts PACKAGE_DIRECTORY");
const root = resolve(dir);
if (realpathSync(root) !== root) throw new Error("Package directory must not use symlinks");
const manifest: Record<string, string> = {};
let total = 0;
for (const name of practiceFiles) {
  const path = join(root, name);
  const stat = lstatSync(path);
  if (!stat.isFile() || realpathSync(path) !== path || stat.size === 0 || stat.size > 25 * 2 ** 20)
    throw new Error(`Unexpected package asset: ${name}`);
  const bytes = readFileSync(path);
  total += bytes.length;
  if (bytes.length !== stat.size || total > 96 * 2 ** 20)
    throw new Error(`Package changed during hashing or exceeded its size limit: ${name}`);
  manifest[name] = createHash("sha256").update(bytes).digest("hex");
}
// Create once in an operator-selected build directory. Do not overwrite an
// existing manifest to make a modified binary appear verified.
writeFileSync(join(root, "manifest.json"), JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
