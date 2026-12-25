import { describe, expect, it } from "bun:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { coverageWorkspaces, formatDuration, lcovPath } from "./run-coverage.ts";

const root = join(import.meta.dir, "../..");

function coverage(...args: string[]) {
  return spawnSync(process.execPath, ["scripts/workspace/run-coverage.ts", ...args], {
    cwd: root,
    encoding: "utf8",
  });
}

describe("coverageWorkspaces", () => {
  it("orders the workspaces by directory", () => {
    const scripts = { "test:coverage": "vitest run --coverage" };
    expect(
      coverageWorkspaces([
        { dir: "packages/b", name: "b", scripts },
        { dir: "packages/a", name: "a", scripts },
      ]),
    ).toEqual(["packages/a", "packages/b"]);
  });

  it("refuses a workspace whose coverage nobody would measure", () => {
    expect(() =>
      coverageWorkspaces([{ dir: "packages/a", name: "a", scripts: { test: "vitest run" } }]),
    ).toThrow('packages/a has no "test:coverage" script');
  });
});

describe("the command", () => {
  // run-workspaces.test.ts pins which workspaces there are.
  it("names a report of every workspace for the upload", () => {
    const { status, stdout } = coverage("--print-lcov-paths");
    expect(status).toBe(0);
    const reports = stdout.trim().split(",");
    expect(reports).toContain(`./${lcovPath("packages/problem-sdk")}`);
    expect(reports.length).toBeGreaterThan(1);
  });

  it("refuses arguments that it does not know", () => {
    const { status, stderr } = coverage("--shard", "packages");
    expect(status).toBe(2);
    expect(stderr).toContain("Usage:");
  });
});

it("lets the upload in CI take its files from the command", () => {
  const workflow = readFileSync(join(root, ".github/workflows/ci.yml"), "utf8");
  expect(workflow).toContain("run-coverage.ts --print-lcov-paths");
  // Codecov judges a commit once all uploads are there, and there is one.
  expect(workflow.match(/codecov\/codecov-action@/gu)).toHaveLength(1);
});

describe("formatDuration", () => {
  it("should format sub-minute durations as seconds with one decimal place", () => {
    expect(formatDuration(1234)).toBe("1.2s");
    expect(formatDuration(59_900)).toBe("59.9s");
    expect(formatDuration(0)).toBe("0.0s");
  });

  it("should format minute-plus durations as minutes and seconds", () => {
    expect(formatDuration(65_000)).toBe("1m5.0s");
    expect(formatDuration(125_400)).toBe("2m5.4s");
  });
});
