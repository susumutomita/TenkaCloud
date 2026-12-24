import { chmodSync, existsSync, mkdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { isApplicationProblem, SINGLE_CHECK } from "./definition";
import { cdkProjects, startCommand } from "./source";

/** A complete answer check in a few lines, to be replaced by the organizer's own question. */
const STACK_NAME_CHECK = `#!/bin/sh
# Judges one answer. Exit 0: correct. Exit 1: wrong. Any other exit: the check itself failed,
# and the team loses nothing.
#
# The answer arrives on standard input. $TENKACLOUD_STACKS is a JSON file with the current
# stacks and their outputs, and $TENKACLOUD_STACK_NAMES lists one stack name per line.
# "aws" and the AWS SDKs reach the application's simulated AWS account without any settings.
read -r answer || [ -n "$answer" ] || exit 1
grep -Fqx -- "$answer" "$TENKACLOUD_STACK_NAMES"
`;

function draftId(application: string): string {
  const words = basename(application)
    .toLowerCase()
    .split(/[^a-z0-9]+/u)
    .filter(Boolean)
    .join("-")
    .slice(0, 28);
  const name = words.endsWith("-") ? words.slice(0, -1) : words;
  return name.length >= 3 ? name : `app-${name || "local"}`;
}

function draftMetadata(id: string, name: string) {
  return {
    id,
    name,
    category: "Challenge",
    status: "draft",
    difficulty: 1,
    estimatedDuration: "30 分",
    shortDescription: `${name} が動く環境を調べる問題です。`,
    description: "取り込んだアプリの下書きです。問題文、配点、checks を書き換えて使ってください。",
    instructions:
      "この環境では、アプリが AWS のスタックとしてデプロイされています。\n\nデプロイされたスタックの名前を 1 つ答えてください。",
    tags: ["application"],
    exposedPorts: [{ port: 443, name: "アプリの画面と AWS API (HTTPS)" }],
    learningGoals: ["アプリがどのスタックで構成されているかを読み取る"],
    runtime: { provider: "aws", engine: "application", entry: "application.json" },
    scoring: { kind: "verify", points: 100 },
    i18n: {
      en: {
        name,
        shortDescription: `Explore an environment in which ${name} runs.`,
        description: "A draft for an imported application. Replace the text, points and checks.",
        instructions:
          "The application runs as AWS stacks in this environment.\n\nAnswer with the name of one deployed stack.",
        learningGoals: ["Read which stacks an application consists of"],
      },
    },
  };
}

export interface ApplicationDraft {
  readonly directory: string;
  readonly created: boolean;
}

/**
 * The problem directory of `path`. An application itself gets a draft under `drafts`, made once
 * from its own files; the application's directory is only read.
 */
export function applicationProblemDirectory(path: string, drafts: string): ApplicationDraft {
  if (isApplicationProblem(path)) return { directory: path, created: false };
  const start = startCommand(path);
  if (!start)
    throw new Error(
      `${path} is not an application problem, and it has no "local" target in a Makefile and no "local" script in a package.json. Name a problem directory with an application.json instead.`,
    );
  const id = draftId(path);
  const directory = join(drafts, id);
  if (existsSync(directory)) return { directory, created: false };
  mkdirSync(drafts, { recursive: true, mode: 0o700 });
  const staged = join(drafts, `.${id}.new`);
  rmSync(staged, { recursive: true, force: true });
  mkdirSync(join(staged, "checks"), { recursive: true, mode: 0o700 });
  const json = (name: string, value: unknown) =>
    writeFileSync(join(staged, name), `${JSON.stringify(value, undefined, 2)}\n`);
  json("metadata.json", draftMetadata(id, basename(path)));
  json("application.json", {
    version: 1,
    directory: path,
    command: start.command,
    checks: { [SINGLE_CHECK]: { command: ["./checks/stack-name.sh"] } },
  });
  writeFileSync(join(staged, "checks", "stack-name.sh"), STACK_NAME_CHECK);
  chmodSync(join(staged, "checks", "stack-name.sh"), 0o700);
  renameSync(staged, directory);
  return { directory, created: true };
}

/** What the organizer is told about an application that the host read. */
export function describeApplication(path: string): string {
  const start = startCommand(path);
  const projects = cdkProjects(path);
  return [
    start ? `start command: ${start.command.join(" ")} (${start.file})` : "start command: set",
    projects.length ? `CDK: ${projects.join(", ")}` : "CDK: none found",
  ].join("; ");
}
