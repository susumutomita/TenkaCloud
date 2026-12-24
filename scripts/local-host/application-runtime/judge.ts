import { spawn } from "node:child_process";
import { createHash, timingSafeEqual } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { VerifyResult } from "../container/verify-client";
import type { Judge } from "./definition";
import { type ApplicationStack, sdkEnvironment } from "./stacks";

const TIME_LIMIT_MS = 30_000;
/** What a participant can read of a checker's explanation. */
const MAX_MESSAGE = 1_900;
const MAX_ERROR = 500;

function equal(left: string, right: string): boolean {
  const hash = (value: string) => createHash("sha256").update(value).digest();
  return timingSafeEqual(hash(left), hash(right));
}

function killGroup(pid: number): void {
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    // It ended between the time limit and the signal.
  }
}

/** The value of `Stack.OutputKey`, which must exist: a wrong answer is not the explanation. */
export function outputValue(stacks: readonly ApplicationStack[], name: string): string {
  const [stackName, key = ""] = name.split(".", 2);
  const value = stacks.find((stack) => stack.name === stackName)?.outputs[key];
  if (value === undefined)
    throw new Error(`The application has no stack output ${name}. Ask the organizer.`);
  return value;
}

export interface JudgeContext {
  readonly problemDirectory: string;
  readonly checkId: string;
  readonly teamId: string;
  readonly stacks: readonly ApplicationStack[];
  /** Where the application's simulator wrote the AWS SDK settings, when it has one. */
  readonly sdkDirectory?: string;
}

/**
 * The organizer's own checker. The answer reaches it on standard input only, never as an
 * argument or in a shell command. Exit 0 is correct and 1 is wrong; every other end is a
 * failure of the checker, which costs the team nothing.
 */
async function runChecker(
  command: readonly string[],
  submission: string,
  context: JudgeContext,
  timeLimitMs: number,
): Promise<VerifyResult> {
  const [program = "", ...parameters] = command;
  const files = mkdtempSync(join(tmpdir(), "tenkacloud-check-"));
  try {
    const stacks = join(files, "stacks.json");
    const names = join(files, "stack-names.txt");
    writeFileSync(stacks, JSON.stringify(context.stacks, undefined, 2), { mode: 0o600 });
    writeFileSync(names, context.stacks.map((stack) => `${stack.name}\n`).join(""), {
      mode: 0o600,
    });
    const child = spawn(
      program.startsWith("./") ? resolve(context.problemDirectory, program) : program,
      parameters,
      {
        cwd: context.problemDirectory,
        detached: true,
        stdio: ["pipe", "pipe", "pipe"],
        env: {
          PATH: process.env.PATH,
          HOME: process.env.HOME,
          LANG: process.env.LANG,
          TENKACLOUD_CHECK: context.checkId,
          TENKACLOUD_TEAM: context.teamId,
          TENKACLOUD_STACKS: stacks,
          TENKACLOUD_STACK_NAMES: names,
          ...(context.sdkDirectory ? sdkEnvironment(context.sdkDirectory) : {}),
        },
      },
    );
    const output = { stdout: "", stderr: "" };
    for (const stream of ["stdout", "stderr"] as const)
      child[stream].setEncoding("utf8").on("data", (text: string) => {
        if (output[stream].length < 16_384) output[stream] += text;
      });
    child.stdin.on("error", () => {
      // A checker that decides without reading the whole answer closes the pipe early.
    });
    child.stdin.end(submission);
    let late = false;
    const timer = setTimeout(() => {
      late = true;
      if (child.pid) killGroup(child.pid);
    }, timeLimitMs);
    const code = await new Promise<number | null>((done, fail) => {
      child.once("error", fail);
      child.once("close", done);
    })
      .catch((error: Error) => {
        output.stderr = error.message;
        return null;
      })
      .finally(() => clearTimeout(timer));
    if (late) throw new Error("The answer check took too long. Nothing was scored; try again.");
    if (code !== 0 && code !== 1) {
      // The reason can name files or the answer, so only the organizer's terminal gets it.
      const reason = output.stderr.trim().slice(-MAX_ERROR);
      console.error(`Answer check ${context.checkId} failed (exit code ${code}). ${reason}`);
      throw new Error("The answer check failed. Nothing was scored; ask the organizer.");
    }
    const message = output.stdout.trim().slice(0, MAX_MESSAGE);
    return { correct: code === 0, ...(message ? { message } : {}) };
  } finally {
    rmSync(files, { recursive: true, force: true });
  }
}

/** Decides one answer from the application's present state. */
export async function judge(
  rule: Judge,
  submission: string,
  context: JudgeContext,
  timeLimitMs = TIME_LIMIT_MS,
): Promise<VerifyResult> {
  if ("output" in rule)
    return { correct: equal(submission.trim(), outputValue(context.stacks, rule.output)) };
  return runChecker(rule.command, submission, context, timeLimitMs);
}
