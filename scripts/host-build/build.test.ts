import { afterEach, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { computeContentDigest } from "../../packages/problem-sdk/src/content-digest";
import { readCatalogSelection } from "../problem-pack/catalog-read";
import { buildHosting, runBuildCommand } from "./build";

const SYNTHETIC_BUILD =
  "console.log('synthetic build report'); console.error('synthetic build warning');";

test("summary output captures a successful build report instead of streaming it", async () => {
  const result = await runBuildCommand(["-e", SYNTHETIC_BUILD], tmpdir(), "summary");
  expect(result.code).toBe(0);
  expect(result.report).toContain("synthetic build report");
  expect(result.report).toContain("synthetic build warning");
});

test("summary output keeps the failed build report and exit code", async () => {
  const result = await runBuildCommand(
    ["-e", `${SYNTHETIC_BUILD} process.exit(3);`],
    tmpdir(),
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
  mkdirSync(join(root, ".tenkacloud/host-build"), { recursive: true });
  for (const app of ["application-admin-console", "participant-portal"]) {
    const directory = join(root, "apps", app);
    mkdirSync(directory, { recursive: true });
    // Real subprocess pipeline with a tiny app-owned build command; no Vite/network required.
    writeFileSync(
      join(directory, "package.json"),
      JSON.stringify({
        scripts: { vite: `${JSON.stringify(process.execPath)} emit.ts` },
      }),
    );
    writeFileSync(
      join(directory, "emit.ts"),
      `
      import { mkdirSync, writeFileSync } from "node:fs";
      const directory = "../../.tenkacloud/host-build/${app}";
      mkdirSync(directory, { recursive: true });
      writeFileSync(directory + "/host.html", "<html>built by fixture</html>");
    `,
    );
  }
  return root;
}

afterEach(() => {
  for (const root of buildFixtures.splice(0)) rmSync(root, { recursive: true, force: true });
});

test("a build leaves both interfaces and names the catalog they were built from", async () => {
  const root = buildFixture();
  await buildHosting(root, "summary");
  for (const app of ["application-admin-console", "participant-portal"])
    expect(readFileSync(join(root, ".tenkacloud/host-build", app, "host.html"), "utf8")).toContain(
      "built by fixture",
    );
  expect(readFileSync(join(root, ".tenkacloud/host-build/catalog-selection.json"), "utf8")).toBe(
    readCatalogSelection(root),
  );
});

test("a build without a selected catalog, or whose interface is missing, fails", async () => {
  const empty = buildFixture();
  rmSync(join(empty, ".tenkacloud/catalog-store/selected.json"));
  await expect(buildHosting(empty, "summary")).rejects.toThrow("No downloaded problem catalog");
  const silent = buildFixture();
  writeFileSync(join(silent, "apps/participant-portal/emit.ts"), "");
  await expect(buildHosting(silent, "summary")).rejects.toThrow("produced no host.html");
});
