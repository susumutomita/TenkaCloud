import { expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";

const ROOT = join(import.meta.dir, "../..");
const CRATES = join(ROOT, "rust/crates");

/** The files outside `rust/` that compiling the executable reads. */
function readByTheBuild(): string[] {
  const sources = readdirSync(CRATES, { recursive: true, encoding: "utf8" })
    .filter((path) => /^[^/]+\/(?:build\.rs|src\/.+\.rs)$/u.test(path))
    .map((path) => join(CRATES, path));
  const found = sources.flatMap((source) => {
    const [compiled = ""] = readFileSync(source, "utf8").split("#[cfg(test)]");
    // `include_str!` counts from its own file, a build script from its crate.
    const from = join(source, "..");
    const named = compiled.matchAll(/(?:include_str!\(\s*|let path = )"((?:\.\.\/)+[^"]+)"/gu);
    return [...named].map(([, path]) => relative(ROOT, join(from, path ?? "")));
  });
  return [...new Set(found)].filter((path) => !path.startsWith("rust/")).sort();
}

test("the container image is built from every file that the executable reads", () => {
  const dockerfile = readFileSync(join(ROOT, "docker/host/Dockerfile"), "utf8");
  const [, stage = ""] = dockerfile.split(" AS executable\n");
  const copied = [...stage.matchAll(/^COPY (?!--)(\S+) /gmu)].map(([, path]) => path ?? "");
  const needed = readByTheBuild();
  expect(needed).toContain("package.json");
  expect(needed.filter((path) => !copied.some((from) => path.startsWith(from)))).toEqual([]);
});
