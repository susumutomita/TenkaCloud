import { type Dirent, existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { z } from "zod";

/**
 * What an application's own files say about it: the command that starts it, and the
 * CloudFormation stacks its CDK program deploys. Nothing here runs the application.
 */

/** Directories that never hold an application's own definition files. */
const SKIPPED = new Set(["node_modules", ".git", ".venv"]);
const MAX_DEPTH = 8;
const MAX_DIRECTORIES = 20_000;

/** The name by which an application declares that it runs on one machine. */
const START_TARGET = "local";

const PACKAGE_RUNNERS = [
  ["bun.lock", "bun"],
  ["bun.lockb", "bun"],
  ["pnpm-lock.yaml", "pnpm"],
  ["yarn.lock", "yarn"],
] as const;

export interface StartCommand {
  readonly command: readonly string[];
  /** The file that declares it, for the organizer. */
  readonly file: string;
}

/** `make local` when the Makefile has a `local` target, else the package's `local` script. */
export function startCommand(directory: string): StartCommand | undefined {
  for (const file of ["GNUmakefile", "makefile", "Makefile"]) {
    const path = join(directory, file);
    if (!existsSync(path)) continue;
    // A target line, not a `local := value` assignment.
    if (new RegExp(`^${START_TARGET}\\s*::?(?!=)`, "mu").test(readFileSync(path, "utf8")))
      return { command: ["make", START_TARGET], file };
    break;
  }
  const manifest = join(directory, "package.json");
  if (!existsSync(manifest)) return undefined;
  const { scripts } = z
    .looseObject({ scripts: z.record(z.string(), z.string()).optional() })
    .parse(JSON.parse(readFileSync(manifest, "utf8")));
  if (!scripts?.[START_TARGET]) return undefined;
  const runner = PACKAGE_RUNNERS.find(([lock]) => existsSync(join(directory, lock)))?.[1] ?? "npm";
  return { command: [runner, "run", START_TARGET], file: "package.json" };
}

function entriesOf(path: string): Dirent[] {
  try {
    return readdirSync(path, { withFileTypes: true });
  } catch {
    // A running application adds and removes directories while they are read.
    return [];
  }
}

/** Breadth first and bounded; links are not followed, so it stays inside the application. */
function* directories(root: string): Generator<{ path: string; entries: Dirent[] }> {
  const queue = [{ path: root, depth: 0 }];
  for (let index = 0; index < Math.min(queue.length, MAX_DIRECTORIES); index++) {
    const { path, depth } = queue[index] as { path: string; depth: number };
    const entries = entriesOf(path);
    yield { path, entries };
    if (depth === MAX_DEPTH || isAssembly(entries)) continue;
    for (const entry of entries)
      if (entry.isDirectory() && !SKIPPED.has(entry.name))
        queue.push({ path: join(path, entry.name), depth: depth + 1 });
  }
}

/** The CDK writes its version to a file named `cdk.out` beside the manifest. */
function isAssembly(entries: readonly Dirent[]): boolean {
  const files = new Set(entries.filter((entry) => entry.isFile()).map((entry) => entry.name));
  return files.has("cdk.out") && files.has("manifest.json");
}

/** Where the application declares CDK programs, relative to its directory. */
export function cdkProjects(directory: string): readonly string[] {
  const found: string[] = [];
  for (const { path, entries } of directories(directory))
    if (entries.some((entry) => entry.isFile() && entry.name === "cdk.json"))
      found.push(relative(directory, join(path, "cdk.json")));
  return found.sort((left, right) => left.localeCompare(right));
}

export interface AssemblyStack {
  readonly name: string;
  /** Absent when the CDK program leaves the region to the deployment. */
  readonly region?: string;
}

const AssemblySchema = z.looseObject({
  artifacts: z
    .record(
      z.string(),
      z.looseObject({
        type: z.string(),
        environment: z.string().optional(),
        properties: z
          .looseObject({ stackName: z.string().optional(), directoryName: z.string().optional() })
          .optional(),
      }),
    )
    .default({}),
});

function readAssembly(directory: string): AssemblyStack[] {
  const { artifacts } = AssemblySchema.parse(
    JSON.parse(readFileSync(join(directory, "manifest.json"), "utf8")),
  );
  return Object.entries(artifacts).flatMap(([id, artifact]) => {
    // A CDK stage is an assembly of its own inside this one.
    if (artifact.type === "cdk:cloud-assembly" && artifact.properties?.directoryName)
      return readAssembly(join(directory, artifact.properties.directoryName));
    if (artifact.type !== "aws:cloudformation:stack") return [];
    const region = /^aws:\/\/[^/]+\/([a-z0-9-]+)$/u.exec(artifact.environment ?? "")?.[1];
    return [
      {
        name: artifact.properties?.stackName ?? id,
        ...(region && region !== "unknown-region" ? { region } : {}),
      },
    ];
  });
}

export interface CdkOutput {
  /** Every stack of the programs that were synthesized for this start, however many there are. */
  readonly stacks: readonly AssemblyStack[];
  /** A CDK command synthesizes or deploys now. It can be silent for minutes meanwhile. */
  readonly working: boolean;
}

/** What the CDK programs of an application wrote at or after `since`; older output is of another start. */
export function cdkOutput(directory: string, since: number): CdkOutput {
  const stacks = new Map<string, AssemblyStack>();
  let working = false;
  for (const { path, entries } of directories(directory)) {
    working ||= entries.some((entry) => isHeldLock(path, entry));
    for (const stack of isAssembly(entries) ? stacksOf(path, since) : [])
      stacks.set(stack.name, stack);
  }
  return { stacks: [...stacks.values()], working };
}

function stacksOf(directory: string, since: number): AssemblyStack[] {
  try {
    const { mtimeMs } = statSync(join(directory, "manifest.json"));
    return mtimeMs < since ? [] : readAssembly(directory);
  } catch (error) {
    // The CDK is still writing it, or the application removed it; the next look sees the rest.
    if (error instanceof SyntaxError || (error instanceof Error && "code" in error)) return [];
    throw error;
  }
}

/** The CDK holds these files in its output while it works, each with its own process ID. */
function isHeldLock(directory: string, entry: Dirent): boolean {
  if (!entry.isFile() || !/^(?:synth|read\.\d+\.\d+)\.lock$/u.test(entry.name)) return false;
  try {
    process.kill(Number(readFileSync(join(directory, entry.name), "utf8")), 0);
    return true;
  } catch (error) {
    // A command that was killed leaves its lock behind; one of another user is still running.
    return error instanceof Error && "code" in error && error.code === "EPERM";
  }
}
