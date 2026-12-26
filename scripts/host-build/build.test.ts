import { afterEach, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { computeContentDigest } from "../../packages/problem-sdk/src/content-digest";
import { readCatalogSelection } from "../problem-pack/catalog-read";
import { buildHosting, runBuildCommand } from "./build";
import { buildProblemAssets } from "./problem-assets";

const SYNTHETIC_BUILD =
  "console.log('synthetic build report'); console.error('synthetic build warning');";

test("summary output captures a successful build report instead of streaming it", async () => {
  const result = await runBuildCommand(
    { line: [process.execPath, "-e", SYNTHETIC_BUILD], cwd: tmpdir() },
    "summary",
  );
  expect(result.code).toBe(0);
  expect(result.report).toContain("synthetic build report");
  expect(result.report).toContain("synthetic build warning");
});

test("summary output keeps the failed build report and exit code", async () => {
  const result = await runBuildCommand(
    { line: [process.execPath, "-e", `${SYNTHETIC_BUILD} process.exit(3);`], cwd: tmpdir() },
    "summary",
  );
  expect(result.code).toBe(3);
  expect(result.report).toContain("synthetic build warning");
});

const buildFixtures: string[] = [];

function buildFixture(): string {
  const root = mkdtempSync(join(tmpdir(), "host-build-"));
  buildFixtures.push(root);
  const source = join(root, "catalog");
  mkdirSync(join(source, "challenges/example"), { recursive: true });
  writeFileSync(
    join(source, "challenges/example/metadata.json"),
    '{"id":"example","name":"Example"}',
  );
  const digest = computeContentDigest(source, true);
  mkdirSync(join(root, ".tenkacloud/catalog-store/snapshots"), { recursive: true });
  renameSync(source, join(root, ".tenkacloud/catalog-store/snapshots", digest));
  writeFileSync(
    join(root, ".tenkacloud/catalog-store/selected.json"),
    JSON.stringify({
      schemaVersion: 1,
      sources: [{ path: source, commit: "a".repeat(40), digest, problemsRoot: "." }],
    }),
  );
  return root;
}

const EMPTY_BUILD = "process.exit(0);";
const PAGE_BUILD = `
  const { mkdirSync, writeFileSync } = require("node:fs");
  const [directory] = process.argv.slice(1);
  mkdirSync(directory, { recursive: true });
  writeFileSync(directory + "/host.html", "<html>built by fixture</html>");
`;

/** A real child process for each application, but a tiny one that needs no compiler. */
const applications = (admin: string, participant: string) =>
  [
    ["application-admin-console", admin, undefined] as const,
    ["participant-portal", participant, buildProblemAssets] as const,
  ].map(([name, script, finish]) => ({
    name,
    title: name,
    command: (cwd: string, output: string) => ({
      line: [process.execPath, "-e", script, output] as [string, ...string[]],
      cwd,
    }),
    finish,
  }));

afterEach(() => {
  for (const root of buildFixtures.splice(0)) rmSync(root, { recursive: true, force: true });
});

test("a build leaves both interfaces and names the catalog they were built from", async () => {
  const root = buildFixture();
  await buildHosting(root, "summary", applications(PAGE_BUILD, PAGE_BUILD));
  for (const app of ["application-admin-console", "participant-portal"])
    expect(readFileSync(join(root, ".tenkacloud/host-build", app, "host.html"), "utf8")).toContain(
      "built by fixture",
    );
  expect(readFileSync(join(root, ".tenkacloud/host-build/catalog-selection.json"), "utf8")).toBe(
    readCatalogSelection(root),
  );
  expect(
    JSON.parse(
      readFileSync(
        join(root, ".tenkacloud/host-build/participant-portal/problem-assets.json"),
        "utf8",
      ),
    ),
  ).toEqual({ panels: {}, diagrams: {} });
});

test("a build without a selected catalog, or whose interface is missing, fails", async () => {
  const empty = buildFixture();
  rmSync(join(empty, ".tenkacloud/catalog-store/selected.json"));
  const complete = applications(PAGE_BUILD, PAGE_BUILD);
  await expect(buildHosting(empty, "summary", complete)).rejects.toThrow(
    "No downloaded problem catalog",
  );
  const silent = buildFixture();
  const half = applications(PAGE_BUILD, EMPTY_BUILD);
  await expect(buildHosting(silent, "summary", half)).rejects.toThrow("produced no host.html");
});
