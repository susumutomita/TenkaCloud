import { readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { practiceFiles, readPracticePack } from "../landing/keep-it-cold-practice";
import { readPracticeSources } from "../landing/keep-it-cold-release";

const input = process.argv[2];
if (!input) throw new Error("Usage: bun verify-practice-pack.ts EXTRACTED_ARCHIVE");
const directory = resolve(input);
const release = join(directory, "release");
const sourceDirectory = join(directory, "release-sources");
const pack = readPracticePack(release);
const sources = readPracticeSources(sourceDirectory);

function exactFiles(root: string, expected: readonly string[]) {
  const remaining = new Set(expected);
  for (const entry of readdirSync(root, { recursive: true, withFileTypes: true })) {
    const path = join(entry.parentPath, entry.name).slice(root.length + 1);
    if (entry.isDirectory()) {
      if (!expected.some((name) => name.startsWith(`${path}/`))) {
        throw new Error(`Unexpected directory in Keep It Cold public bundle: ${path}`);
      }
    } else if (!entry.isFile() || !remaining.delete(path)) {
      throw new Error(`Unexpected file in Keep It Cold public bundle: ${path}`);
    }
  }
  if (remaining.size) throw new Error("Missing file in Keep It Cold public bundle");
}
exactFiles(release, [...practiceFiles, "manifest.json"]);
exactFiles(sourceDirectory, [
  ...sources.parts.map(({ name }) => name),
  "SHA256SUMS.archive",
  "SHA256SUMS.parts",
]);

const notice = pack?.entries
  .find(([name]) => name === "THIRD_PARTY_NOTICES.txt")?.[1]
  .toString("utf8");
if (
  !notice ||
  notice.includes("not a distribution package") ||
  notice.includes("Private QA only") ||
  !notice.split("\n").includes("Corresponding sources: ../../sources/") ||
  !notice.split("\n").includes(`Source archive SHA-256: ${sources.sha256}`)
) {
  throw new Error("Production notice must link to and pin the included corresponding sources");
}
