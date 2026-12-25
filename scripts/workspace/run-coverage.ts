#!/usr/bin/env bun
/**
 * Runs the tests of every workspace with coverage, one after another, and stops at the first
 * failure. A successful run then rewrites the LCOV source paths for Codecov.
 * `--print-lcov-paths` prints the reports that a run leaves, for the upload in CI.
 */

import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { discoverWorkspaces, type WorkspaceInfo } from "./run-workspaces.ts";

const REPO_ROOT = resolve(import.meta.dir, "../..");
const TASK = "test:coverage";

/** Every workspace has to measure its coverage, so that none is left out in silence. */
export function coverageWorkspaces(workspaces: readonly WorkspaceInfo[]): readonly string[] {
  for (const { dir, scripts } of workspaces)
    if (!(TASK in scripts)) throw new Error(`${dir} has no "${TASK}" script`);
  return workspaces.map(({ dir }) => dir).sort((left, right) => left.localeCompare(right));
}

export function lcovPath(dir: string): string {
  return `${dir}/coverage/lcov.info`;
}

/** Sub-minute durations print as seconds; minute-plus durations print as `<m>m<s>s`. */
export function formatDuration(ms: number): string {
  const totalSeconds = ms / 1000;
  if (totalSeconds < 60) {
    return `${totalSeconds.toFixed(1)}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds - minutes * 60;
  return `${minutes}m${seconds.toFixed(1)}s`;
}

interface TimingResult {
  readonly dir: string;
  readonly durationMs: number;
  readonly success: boolean;
}

function runWorkspace(dir: string): TimingResult {
  console.log(`\n▶ ${dir}`);
  const start = performance.now();
  // Re-entering the same `bun` that is already running this file. mise pins the
  // version, and the process is only ever started by a developer or the CI runner —
  // both own their own PATH.
  // eslint-disable-next-line sonarjs/no-os-command-from-path -- re-entrant bun call
  const { status } = spawnSync("bun", ["run", TASK], {
    cwd: resolve(REPO_ROOT, dir),
    stdio: "inherit",
  });
  return { dir, durationMs: performance.now() - start, success: status === 0 };
}

function printSummary(results: readonly TimingResult[]): void {
  const totalMs = results.reduce((sum, { durationMs }) => sum + durationMs, 0);
  const mark = ({ success }: TimingResult) => (success ? "✅" : "❌");
  console.log("\nCoverage timing summary:");
  for (const result of results)
    console.log(`  ${mark(result)} ${result.dir.padEnd(40)} ${formatDuration(result.durationMs)}`);
  console.log(`  ${"total".padEnd(43)} ${formatDuration(totalMs)}`);

  const summaryPath = process.env.GITHUB_STEP_SUMMARY;
  if (!summaryPath) return;
  const rows = results.map(
    (result) => `| ${mark(result)} \`${result.dir}\` | ${formatDuration(result.durationMs)} |`,
  );
  const markdown = [
    "### Coverage timing summary",
    "",
    "| workspace | duration |",
    "| --- | --- |",
    ...rows,
    `| **total** | **${formatDuration(totalMs)}** |`,
    "",
    "",
  ];
  appendFileSync(summaryPath, markdown.join("\n"));
}

function main(args: readonly string[]): number {
  const dirs = coverageWorkspaces(discoverWorkspaces(REPO_ROOT));
  if (args.length === 1 && args[0] === "--print-lcov-paths") {
    console.log(dirs.map((dir) => `./${lcovPath(dir)}`).join(","));
    return 0;
  }
  if (args.length > 0) {
    console.error("Usage: bun run scripts/workspace/run-coverage.ts [--print-lcov-paths]");
    return 2;
  }
  const results: TimingResult[] = [];
  for (const dir of dirs) {
    results.push(runWorkspace(dir));
    if (!results.at(-1)?.success) break;
  }
  printSummary(results);
  if (results.some(({ success }) => !success)) return 1;
  // eslint-disable-next-line sonarjs/no-os-command-from-path -- re-entrant bun call
  const { status } = spawnSync("bun", ["run", "scripts/workspace/fix-coverage-paths.ts"], {
    cwd: REPO_ROOT,
    stdio: "inherit",
  });
  return status ?? 1;
}

if (import.meta.main) process.exit(main(process.argv.slice(2)));
