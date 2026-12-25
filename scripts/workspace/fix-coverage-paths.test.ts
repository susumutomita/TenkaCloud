import { describe, expect, it } from "bun:test";
import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { prefixCoveragePaths } from "./fix-coverage-paths.ts";

const repoRoot = resolve(import.meta.dir, "../..");

describe("workspace LCOV paths", () => {
  it("maps an SDK report to a real repository source file", () => {
    const report = prefixCoveragePaths(
      "SF:src/content-digest.ts\nDA:1,1\nend_of_record\n",
      "packages/problem-sdk",
    );
    expect(report).toContain("SF:packages/problem-sdk/src/content-digest.ts\n");
    const source = report.match(/^SF:(.+)$/m)?.[1];
    expect(source).toBeDefined();
    if (!source) throw new Error("normalized report has no source file");
    expect(existsSync(resolve(repoRoot, source))).toBe(true);
  });

  it("does not prefix a report twice", () => {
    const report = "SF:src/metadata-parser.ts\nSF:packages/problem-sdk/src/endpoints-metadata.ts\n";
    const once = prefixCoveragePaths(report, "packages/problem-sdk");
    expect(once).toBe(
      "SF:packages/problem-sdk/src/metadata-parser.ts\nSF:packages/problem-sdk/src/endpoints-metadata.ts\n",
    );
    expect(prefixCoveragePaths(once, "packages/problem-sdk")).toBe(once);
  });
});
