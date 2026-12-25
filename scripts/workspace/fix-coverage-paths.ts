#!/usr/bin/env bun
/**
 * Issue #993: Codecov 上の coverage が空になる問題への post-process。
 *
 * vitest --coverage が生成する `packages/<x>/coverage/lcov.info` の SF: 行は
 * **workspace-root 相対** (= `SF:src/foo.ts`) で書かれる。 Codecov はこの SF を
 * repo root から見ようとして file が見つからず、 全行 0% 計算になっていた。
 *
 * 本 script は各 workspace の lcov.info を読み、 `SF:` 行を workspace dir で prefix する。
 * 例: `packages/problem-sdk/coverage/lcov.info` の `SF:src/index.ts`
 *   → `SF:packages/problem-sdk/src/index.ts`
 *
 * 同様の処理は本来 vitest config の `coverage.processFile` などで吸収できるが、
 * CLAUDE.md の 「設定ファイル直接変更禁止」 と整合させるため CLI 後段で処理する。
 */

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { coverageWorkspaces, lcovPath } from "./run-coverage.ts";
import { discoverWorkspaces } from "./run-workspaces.ts";

/** Vitest emits workspace-relative SF paths; Codecov reads them from the repository root. */
export function prefixCoveragePaths(content: string, workspace: string): string {
  return content.replace(/^SF:(.+)$/gm, (record, source: string) => {
    if (/^packages\//u.test(source) || source.startsWith("/")) return record;
    return `SF:${workspace}/${source}`;
  });
}

function main(): void {
  let fixed = 0;
  let skipped = 0;
  for (const dir of coverageWorkspaces(discoverWorkspaces(process.cwd()))) {
    const report = lcovPath(dir);
    const path = resolve(process.cwd(), report);
    if (!existsSync(path)) {
      console.log(`  skip: ${report} (not found)`);
      skipped++;
      continue;
    }
    const content = readFileSync(path, "utf8");
    const updated = prefixCoveragePaths(content, dir);
    if (updated === content) {
      console.log(`  skip: ${report} (already prefixed)`);
      skipped++;
      continue;
    }
    writeFileSync(path, updated, "utf8");
    console.log(`  fix:  ${report}`);
    fixed++;
  }
  console.log(`fix-coverage-paths: ${fixed} fixed, ${skipped} skipped`);
}

if (import.meta.main) main();
