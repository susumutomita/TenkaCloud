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

/** What the image build does not see: directories of the root, and names in any directory. */
function isIgnored(path: string, patterns: readonly string[]): boolean {
  return patterns.some((pattern) => {
    const name = pattern.replace(/^\*\*\//u, "").replace(/\/$/u, "");
    return pattern.startsWith("**/")
      ? path.split("/").includes(name)
      : path === name || path.startsWith(`${name}/`);
  });
}

test("the container image is built from every file that the executable reads", () => {
  const dockerfile = readFileSync(join(ROOT, "docker/host/Dockerfile"), "utf8");
  expect(dockerfile).toContain("\nCOPY . .\n");
  const ignored = readFileSync(join(ROOT, "docker/host/Dockerfile.dockerignore"), "utf8")
    .split("\n")
    .filter((line) => /^[^#!]/u.test(line));
  expect(isIgnored("docs/mcp.md", ignored)).toBe(true);
  expect(isIgnored("packages/problem-sdk/node_modules/a.js", ignored)).toBe(true);
  const needed = readByTheBuild();
  expect(needed).toContain("package.json");
  expect(needed.filter((path) => isIgnored(path, ignored))).toEqual([]);
});
