import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { basename, isAbsolute, join, resolve } from "node:path";
import { z } from "zod";
import type { RawMetadata } from "../../lib/problem-presentation";
import { publicCatalogEntry, publicProblemMetadata } from "../catalog-projection";
import { type ContainerProblem, judgedProblem } from "../container/manifest";
import { organizerProblemContent, type Problem } from "../model";
import { startCommand } from "./source";

/** The key of the only check of a problem with `scoring.kind: "verify"`. */
export const SINGLE_CHECK = "answer";

const Text = z.string().trim().min(1).max(1000);
/** `Stack.OutputKey`; neither part can contain a dot. */
const OutputName = z.string().regex(/^[A-Za-z][A-Za-z0-9-]*\.[A-Za-z0-9]+$/u);

const JudgeSchema = z.union([
  z.strictObject({ output: OutputName }),
  z.strictObject({ command: z.array(Text).min(1) }),
]);
/** How one answer is judged: against a stack output, or by the organizer's own program. */
export type Judge = z.infer<typeof JudgeSchema>;

/** `application.json`: everything that the application's own files do not say. */
const SettingsSchema = z.strictObject({
  version: z.literal(1),
  /** The application's own directory, absolute or relative to this file. */
  directory: Text,
  /** Default: the `local` target of its Makefile, or the `local` script of its package.json. */
  command: z.array(Text).min(1).optional(),
  /** `{name}` becomes the environment's own name and `{port}` a free port of this machine. */
  environment: z.record(z.string().regex(/^[A-Za-z_]\w*$/u), z.string()).default({}),
  /**
   * Text of the output line that says the application is ready. Default: every stack of its CDK
   * programs is deployed, and its start command only waits.
   */
  ready: Text.optional(),
  startTimeoutMinutes: z.number().int().min(1).max(240).default(60),
  /** How many of them can run at the same time on this machine. */
  instances: z.number().int().min(1).max(40).default(1),
  /** Output lines that participants see, found by a text that the line contains. */
  share: z.array(z.strictObject({ label: Text.max(80), line: Text })).default([]),
  /** Stack outputs that participants see. */
  outputs: z.array(OutputName).default([]),
  checks: z.record(z.string(), JudgeSchema),
});

export type ApplicationSettings = Omit<z.infer<typeof SettingsSchema>, "command"> & {
  readonly command: readonly string[];
};

export interface ApplicationDefinition {
  readonly kind: "application";
  readonly problem: ContainerProblem;
  readonly application: ApplicationSettings;
}

export function applicationDefinition(definition: string): ApplicationDefinition {
  const saved = JSON.parse(definition) as ApplicationDefinition;
  if (saved.kind !== "application") throw new Error("Not a pinned application problem.");
  return saved;
}

function readJson(path: string): unknown {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    throw new Error(`Cannot read ${path}: ${error instanceof Error ? error.message : "unknown"}`, {
      cause: error,
    });
  }
}

/** Whether a directory is an application problem, not an application. */
export function isApplicationProblem(directory: string): boolean {
  const path = join(directory, "metadata.json");
  if (!existsSync(path)) return false;
  const { runtime } = z
    .looseObject({ runtime: z.looseObject({ engine: z.string().optional() }).optional() })
    .parse(readJson(path));
  return runtime?.engine === "application";
}

function settings(problemDirectory: string, entry: string): ApplicationSettings {
  const path = join(problemDirectory, entry);
  const parsed = SettingsSchema.safeParse(readJson(path));
  if (!parsed.success) throw new Error(`${path}: ${z.prettifyError(parsed.error)}`);
  const { command, ...rest } = parsed.data;
  const directory = isAbsolute(rest.directory)
    ? rest.directory
    : resolve(problemDirectory, rest.directory);
  if (!statSync(directory, { throwIfNoEntry: false })?.isDirectory())
    throw new Error(`${path}: the application's directory does not exist: ${directory}`);
  const found = command ?? startCommand(directory)?.command;
  if (!found)
    throw new Error(
      `${path}: ${directory} has no "local" target in a Makefile and no "local" script in a package.json. Name the command that starts it in "command".`,
    );
  return { ...rest, directory: realpathSync(directory), command: found };
}

/** Every scored check needs exactly one judge; a forgotten one would only show during the event. */
function assertJudges(problem: ContainerProblem, application: ApplicationSettings): void {
  const scored =
    problem.scoring.kind === "verify"
      ? [SINGLE_CHECK]
      : problem.scoring.checks.map((check) => check.id);
  const judged = Object.keys(application.checks);
  const missing = scored.filter((check) => !judged.includes(check));
  const unknown = judged.filter((check) => !scored.includes(check));
  if (missing.length || unknown.length)
    throw new Error(
      `${problem.problemDir}: "checks" must judge exactly the scored checks (missing: ${missing.join(", ") || "none"}; not scored: ${unknown.join(", ") || "none"}).`,
    );
}

/** One application problem, pinned as it is when the event is created. */
export function loadApplicationProblem(path: string): Problem {
  const problemDir = realpathSync(path);
  const raw = z.looseObject({ id: z.string() }).parse(readJson(join(problemDir, "metadata.json")));
  const metadata: RawMetadata & Record<string, unknown> = raw;
  const problemId = basename(problemDir);
  if (raw.id !== problemId)
    throw new Error(`${problemDir}: the directory must have the problem's id as its name.`);
  if (metadata.runtime?.provider !== "aws" || metadata.runtime.engine !== "application")
    throw new Error(`${problemDir}: runtime must be provider "aws", engine "application".`);
  const { entry } = z
    .looseObject({ entry: z.string().regex(/^[A-Za-z0-9._-]+$/u) })
    .parse(metadata.runtime);
  const problem: ContainerProblem = {
    ...judgedProblem(problemId, metadata),
    problemDir,
    // An application has no Compose file or verifier of the platform's own.
    composePath: "",
    composeProjectName: "",
    challengeEndpoints: {},
    verifyUrl: "",
    secretEnv: [],
  };
  const application = settings(problemDir, entry);
  assertJudges(problem, application);
  const definition: ApplicationDefinition = { kind: "application", problem, application };
  const organizerContent = organizerProblemContent(metadata);
  const catalogPath = `/problems/challenges/${problemId}`;
  return {
    problemId,
    name: problem.name,
    runtime: "application",
    definition: JSON.stringify(definition),
    publicCatalog: publicCatalogEntry(raw, catalogPath),
    organizerMetadata: publicProblemMetadata(raw, catalogPath),
    ...(organizerContent ? { organizerContent } : {}),
  };
}
