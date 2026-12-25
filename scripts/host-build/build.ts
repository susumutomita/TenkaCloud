import { spawn } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { readCatalogSelection } from "../problem-pack/catalog-read";
import { buildProblemAssets } from "./problem-assets";

/** `full` streams the reports; `summary` prints one line per app and the report only on failure. */
export type BuildOutput = "full" | "summary";

/** A program with its arguments, and the directory in which it runs. */
interface BuildCommand {
  readonly line: readonly [string, ...string[]];
  readonly cwd: string;
}

interface Application {
  readonly name: string;
  readonly title: string;
  /** Writes the pages into `output`. */
  readonly command: (repositoryRoot: string, output: string) => BuildCommand;
}

const APPLICATIONS: readonly Application[] = [
  {
    name: "application-admin-console",
    title: "host console",
    command: (repositoryRoot) => ({
      line: [process.execPath, "run", "vite", "build", "--config", "vite.host.config.ts"],
      cwd: join(repositoryRoot, "apps/application-admin-console"),
    }),
  },
  {
    name: "participant-portal",
    title: "participant portal",
    command: (repositoryRoot, output) => ({
      line: [
        ...["cargo", "run", "--locked", "--package", "tenkacloud-wasm-bundle"],
        ...["--", "portal", output],
      ] as [string, ...string[]],
      cwd: join(repositoryRoot, "rust"),
    }),
  },
];

/** Runs `command`; in `summary` mode the child's stdout and stderr are returned, not shown. */
export function runBuildCommand(
  { line: [program, ...args], cwd }: BuildCommand,
  output: BuildOutput,
): Promise<{ code: number | null; report: string }> {
  return new Promise((accept, reject) => {
    const child = spawn(program, args, {
      cwd,
      stdio: output === "full" ? "inherit" : ["ignore", "pipe", "pipe"],
    });
    const chunks: Buffer[] = [];
    child.stdout?.on("data", (chunk: Buffer) => chunks.push(chunk));
    child.stderr?.on("data", (chunk: Buffer) => chunks.push(chunk));
    child.once("error", reject);
    child.once("close", (code) => accept({ code, report: Buffer.concat(chunks).toString() }));
  });
}

export async function buildHosting(
  repositoryRoot: string,
  output: BuildOutput = "full",
  applications: readonly Application[] = APPLICATIONS,
): Promise<void> {
  const { materializeCatalog } = await import("../problem-pack/downloaded-catalog");
  materializeCatalog(repositoryRoot);
  const catalogIdentity = readCatalogSelection(repositoryRoot);
  for (const [index, { name, title, command }] of applications.entries()) {
    const started = performance.now();
    if (output === "summary")
      console.log(`Building the ${title} (${String(index + 1)}/${String(applications.length)})...`);
    const directory = join(repositoryRoot, ".tenkacloud/host-build", name);
    const { code, report } = await runBuildCommand(command(repositoryRoot, directory), output);
    if (code !== 0) {
      process.stderr.write(report);
      throw new Error(
        `Local-host ${name} build failed with exit ${String(code)}. Run bun install first.`,
      );
    }
    // A build that exits 0 without emitting the entry page is still a failed build.
    if (!existsSync(join(directory, "host.html")))
      throw new Error(`Local-host ${name} build produced no host.html.`);
    if (output === "summary")
      console.log(`Built the ${title} in ${((performance.now() - started) / 1000).toFixed(1)}s.`);
  }
  await buildProblemAssets(
    repositoryRoot,
    join(repositoryRoot, ".tenkacloud/host-build/participant-portal"),
  );
  if (readCatalogSelection(repositoryRoot) !== catalogIdentity)
    throw new Error("Catalog selection changed during the build; build again");
  writeFileSync(
    join(repositoryRoot, ".tenkacloud/host-build/catalog-selection.json"),
    catalogIdentity,
  );
}
