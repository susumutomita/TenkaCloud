import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  discoverWorkspaces,
  parseJobs,
  planTask,
  TASKS,
  UsageError,
  type WorkspaceInfo,
} from "./run-workspaces";

/**
 * The repo-parity test below is what a reviewer compares when a workspace is added, removed or
 * moved. Its list is written out rather than derived: deriving it from the same discovery call
 * would make the test agree with whatever the repo happens to contain. Adding a workspace is
 * meant to fail here once, so that a human confirms which of typecheck/test it joins.
 */

const repoRoot = join(import.meta.dir, "../..");

describe("discoverWorkspaces", () => {
  let fixtureRoot: string;

  beforeEach(() => {
    fixtureRoot = mkdtempSync(join(tmpdir(), "run-workspaces-discover-"));
  });

  afterEach(() => {
    rmSync(fixtureRoot, { recursive: true, force: true });
  });

  function writeJson(relativePath: string, value: unknown): void {
    writeFileSync(join(fixtureRoot, relativePath), JSON.stringify(value), "utf8");
  }

  it("should resolve a literal workspace entry and a trailing /* glob", () => {
    writeJson("package.json", { workspaces: ["solo-app", "libs/*"] });

    mkdirSync(join(fixtureRoot, "solo-app"), { recursive: true });
    writeJson("solo-app/package.json", { name: "solo-app", scripts: { build: "echo build" } });

    mkdirSync(join(fixtureRoot, "libs/foo"), { recursive: true });
    writeJson("libs/foo/package.json", {
      name: "@x/foo",
      scripts: { typecheck: "echo tc", test: "echo test" },
    });

    mkdirSync(join(fixtureRoot, "libs/bar"), { recursive: true });
    writeJson("libs/bar/package.json", { name: "@x/bar", scripts: { typecheck: "echo tc" } });

    const workspaces = discoverWorkspaces(fixtureRoot);
    const sorted = [...workspaces].sort((a, b) => a.dir.localeCompare(b.dir));

    expect(sorted).toEqual([
      { dir: "libs/bar", name: "@x/bar", scripts: { typecheck: "echo tc" } },
      { dir: "libs/foo", name: "@x/foo", scripts: { typecheck: "echo tc", test: "echo test" } },
      { dir: "solo-app", name: "solo-app", scripts: { build: "echo build" } },
    ]);
  });

  it("should skip glob entries that are not directories or lack a package.json", () => {
    writeJson("package.json", { workspaces: ["libs/*"] });

    mkdirSync(join(fixtureRoot, "libs/real"), { recursive: true });
    writeJson("libs/real/package.json", { name: "@x/real", scripts: { test: "echo test" } });

    // A stray file sitting next to the workspace directories under libs/*.
    writeFileSync(join(fixtureRoot, "libs/README.md"), "not a workspace", "utf8");

    // A directory with no package.json (e.g. a scratch folder) must not crash discovery.
    mkdirSync(join(fixtureRoot, "libs/empty"), { recursive: true });

    const workspaces = discoverWorkspaces(fixtureRoot);

    expect(workspaces).toEqual([
      { dir: "libs/real", name: "@x/real", scripts: { test: "echo test" } },
    ]);
  });

  it("should throw when a workspaces glob points at a missing directory", () => {
    writeJson("package.json", { workspaces: ["nowhere/*"] });

    expect(() => discoverWorkspaces(fixtureRoot)).toThrow(/nowhere/);
  });
});

describe("planTask", () => {
  const scriptsAll = { typecheck: "x", test: "x" };

  function ws(dir: string, scripts: Record<string, string> = scriptsAll): WorkspaceInfo {
    return { dir, name: dir, scripts };
  }

  it("should throw for a task that it does not run", () => {
    for (const task of ["lint", "build", "test:coverage"])
      expect(() => planTask(task, [ws("packages/a")])).toThrow(/unknown task/i);
  });

  it("should throw when a task resolves to zero workspaces", () => {
    expect(() => planTask("typecheck", [ws("packages/a", { test: "x" })])).toThrow(
      /zero workspaces/i,
    );
  });

  it("should order by directory and name what it skips", () => {
    const plan = planTask("typecheck", [
      ws("packages/z"),
      ws("packages/m", { test: "x" }),
      ws("packages/a"),
    ]);
    expect(plan.included.map(({ dir }) => dir)).toEqual(["packages/a", "packages/z"]);
    expect(plan.skipped.map(({ dir }) => dir)).toEqual(["packages/m"]);
  });
});

describe("repo parity (the reviewable seam)", () => {
  const workspaces = discoverWorkspaces(repoRoot);
  const expected = [
    "packages/ai-eval",
    "packages/coordination-plugin-sdk",
    "packages/portal-plugin-sdk",
    "packages/problem-runtime",
    "packages/problem-sdk",
    "packages/security-harness",
  ];

  it.each([...TASKS])("should plan %s across every workspace", (task) => {
    expect(workspaces).toHaveLength(expected.length);
    expect(planTask(task, workspaces).included.map(({ dir }) => dir)).toEqual(expected);
  });
});

/**
 * `--jobs` exists because the serial chain left a 4-core CI runner mostly idle: `typecheck` spent
 * 51.9s of wall time for 1m33s of CPU, i.e. under two cores busy, since one `tsc --noEmit` cannot
 * use more than one. The default stays 1 so a developer's terminal keeps its readable, fail-fast
 * output; CI opts in.
 */
describe("parseJobs", () => {
  it("should default to 1 (serial) when no --jobs is given", () => {
    expect(parseJobs([])).toBe(1);
  });

  it("should accept both --jobs <n> and --jobs=<n>", () => {
    expect(parseJobs(["--jobs", "4"])).toBe(4);
    expect(parseJobs(["--jobs=4"])).toBe(4);
  });

  it("should reject a non-positive, non-numeric, or missing value", () => {
    expect(() => parseJobs(["--jobs", "0"])).toThrow(UsageError);
    expect(() => parseJobs(["--jobs", "-2"])).toThrow(UsageError);
    expect(() => parseJobs(["--jobs", "many"])).toThrow(UsageError);
    expect(() => parseJobs(["--jobs"])).toThrow(UsageError);
  });

  it("should reject an unknown argument instead of silently ignoring it", () => {
    expect(() => parseJobs(["--parallel", "4"])).toThrow(UsageError);
  });
});
