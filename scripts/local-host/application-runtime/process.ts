import { execFile, spawn } from "node:child_process";
import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";

const run = promisify(execFile);

/** Ctrl+C first, as in a terminal: that is the end an application's own script handles. */
const STOP_STEPS = [
  { signal: "SIGINT", waitMs: 90_000 },
  { signal: "SIGTERM", waitMs: 30_000 },
  { signal: "SIGKILL", waitMs: 10_000 },
] as const;

/** Settings of the host's own run that must not decide how the application runs. */
const HOST_ONLY = /^(?:AWS_|TENKACLOUD_|MAKE(?:FLAGS|LEVEL|OVERRIDES)$|MFLAGS$|LOCAL_ARGS$)/u;

/**
 * The organizer's environment without the host's settings. Real AWS credentials of this
 * machine stay out: an application that needs them must name them in its own settings.
 */
export function applicationEnvironment(
  base: Readonly<Record<string, string | undefined>>,
  added: Readonly<Record<string, string>>,
): Record<string, string> {
  const kept = Object.entries(base).filter(
    (entry): entry is [string, string] => entry[1] !== undefined && !HOST_ONLY.test(entry[0]),
  );
  return {
    ...Object.fromEntries(kept),
    AWS_CONFIG_FILE: "/dev/null",
    AWS_SHARED_CREDENTIALS_FILE: "/dev/null",
    AWS_EC2_METADATA_DISABLED: "true",
    ...added,
  };
}

function quoted(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

/**
 * The simulator under the name an application looks for. It starts the host's own simulator
 * and notes the directory in which the application asks for the AWS SDK settings, because
 * that directory leads to the application's stacks.
 */
function writeSimulator(directory: string, binary: string): string {
  const bin = join(directory, "bin");
  mkdirSync(bin, { mode: 0o700 });
  const path = join(bin, "tenkacloud-simulator");
  writeFileSync(
    path,
    `#!/bin/sh
note() {
  case $1 in /*) ;; *) set -- "$PWD/$1" ;; esac
  printf '%s\\n' "$1" > ${quoted(join(directory, "sdk"))}
}
previous=
for argument in "$@"; do
  case $previous in -aws-sdk-dir | --aws-sdk-dir) note "$argument" ;; esac
  case $argument in -aws-sdk-dir=* | --aws-sdk-dir=*) note "\${argument#*=}" ;; esac
  previous=$argument
done
exec ${quoted(binary)} "$@"
`,
    { mode: 0o700 },
  );
  return path;
}

export interface Launch {
  readonly command: readonly string[];
  /** The application's own directory, which this host never writes to. */
  readonly cwd: string;
  readonly environment: Readonly<Record<string, string>>;
  readonly simulatorBinary?: string;
}

/** How the start command ended, for a sentence such as "ended with exit code 2". */
export interface Exit {
  readonly code: number | null;
  readonly signal: string | null;
}

/** One start of an application: its process group and the private files this host keeps of it. */
export class ApplicationProcess {
  private ending: Promise<void> | undefined;

  constructor(
    readonly directory: string,
    private readonly steps: readonly {
      readonly signal: NodeJS.Signals;
      readonly waitMs: number;
    }[] = STOP_STEPS,
  ) {}

  get log(): string {
    return join(this.directory, "output.log");
  }

  /**
   * Runs in its own session, so Ctrl+C on the host reaches it only through `stop`. The result
   * settles when the start command ended and nothing that it started is left in its group.
   */
  async launch(options: Launch, base = process.env): Promise<{ readonly exited: Promise<Exit> }> {
    rmSync(this.directory, { recursive: true, force: true });
    mkdirSync(this.directory, { recursive: true, mode: 0o700 });
    const simulator = options.simulatorBinary
      ? writeSimulator(this.directory, options.simulatorBinary)
      : undefined;
    const environment = applicationEnvironment(base, {
      ...(simulator
        ? {
            TENKA_SIMULATOR: simulator,
            PATH: `${join(this.directory, "bin")}:${base.PATH ?? ""}`,
          }
        : {}),
      ...options.environment,
    });
    const output = openSync(this.log, "a", 0o600);
    try {
      const child = spawn(
        "/bin/sh",
        [
          "-c",
          // The identity is on disk before the application's first instruction.
          'LC_ALL=C TZ=UTC ps -o lstart= -p $$ > "$0/started" && echo $$ > "$0/pid" && exec "$@"',
          this.directory,
          ...options.command,
        ],
        {
          cwd: options.cwd,
          env: environment,
          detached: true,
          stdio: ["ignore", output, output],
        },
      );
      await new Promise<void>((resolve, reject) => {
        child.once("spawn", resolve);
        child.once("error", reject);
      });
      const exited = new Promise<Exit>((resolve, reject) => {
        child.once("exit", (code, signal) => {
          this.end(child.pid as number).then(() => resolve({ code, signal }), reject);
        });
      });
      return { exited };
    } finally {
      closeSync(output);
    }
  }

  private read(name: string): string | undefined {
    const path = join(this.directory, name);
    return existsSync(path) ? readFileSync(path, "utf8").trim() || undefined : undefined;
  }

  private pid(): number | undefined {
    const pid = Number(this.read("pid"));
    return Number.isSafeInteger(pid) && pid > 1 ? pid : undefined;
  }

  /** The start command itself, not a later process that was given the same number. */
  async running(): Promise<boolean> {
    const pid = this.pid();
    if (!pid) return false;
    try {
      const { stdout } = await run("ps", ["-o", "lstart=,stat=", "-p", String(pid)], {
        env: { PATH: process.env.PATH, LC_ALL: "C", TZ: "UTC" },
      });
      const [, started, state] = /^(.*\S)\s+(\S+)\s*$/u.exec(stdout) ?? [];
      return started?.trim() === this.read("started") && !state?.startsWith("Z");
    } catch {
      return false;
    }
  }

  /** The processes that the start command runs now, and the processor time they used. */
  async activity(pid = this.pid()): Promise<ProcessActivity> {
    const { stdout } = await run("ps", ["-A", "-o", "pgid=,pid=,stat=,time="]);
    const members = stdout
      .split("\n")
      .map((line) => line.trim().split(/\s+/u))
      .filter(([group, , state]) => Number(group) === pid && !state?.startsWith("Z"));
    return {
      members: members
        .map(([, member]) => member)
        .sort((left, right) => Number(left) - Number(right))
        .join(" "),
      cpuMs: members.reduce((total, [, , , time]) => total + durationMs(time ?? ""), 0),
    };
  }

  /** The private directory of the AWS SDK settings, once the application asked for one. */
  sdkDirectory(): string | undefined {
    return this.read("sdk");
  }

  markReady(values: unknown): void {
    writeFileSync(join(this.directory, "ready.json"), JSON.stringify(values), { mode: 0o600 });
  }

  ready(): unknown {
    const text = this.read("ready.json");
    return text === undefined ? undefined : (JSON.parse(text) as unknown);
  }

  /** Ends the start command and everything in its process group. */
  async stop(): Promise<void> {
    const pid = this.pid();
    if (!pid) return;
    if (!this.ending && !(await this.running())) return;
    await this.end(pid);
  }

  /** A group keeps its number while it has a member, so the signals reach no other program. */
  private end(pid: number): Promise<void> {
    this.ending ??= this.signalUntilGone(pid);
    return this.ending;
  }

  private async signalUntilGone(pid: number): Promise<void> {
    for (const { signal, waitMs } of this.steps) {
      if (!signalGroup(pid, signal)) return;
      const deadline = Date.now() + waitMs;
      while (Date.now() < deadline) {
        if (!(await this.activity(pid)).members) return;
        await delay(200);
      }
    }
    throw new Error("The application did not stop. Stop its processes, then try again.");
  }
}

export interface ProcessActivity {
  /** The process IDs as one comparable text; empty when nothing runs. */
  readonly members: string;
  readonly cpuMs: number;
}

/** Reads the times of `ps`: 1-02:03:04 on Linux, 3:04.56 on macOS. */
function durationMs(text: string): number {
  const [clock = "", days = "0"] = text.split("-").reverse();
  const seconds = clock.split(":").reduce((total, part) => total * 60 + Number(part), 0);
  return (Number(days) * 86_400 + seconds) * 1000;
}

/** False when the group has no process any more. */
function signalGroup(pid: number, signal: NodeJS.Signals): boolean {
  try {
    process.kill(-pid, signal);
    return true;
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ESRCH") return false;
    throw error;
  }
}

/** Follows a log that another process writes, one complete line at a time. */
export class LineReader {
  private offset = 0;
  private partial = Buffer.alloc(0);

  constructor(private readonly path: string) {}

  read(): string[] {
    const file = openSync(this.path, "r");
    const chunks = [this.partial];
    try {
      const buffer = Buffer.alloc(64 * 1024);
      for (;;) {
        const size = readSync(file, buffer, 0, buffer.length, this.offset);
        if (size === 0) break;
        chunks.push(Buffer.from(buffer.subarray(0, size)));
        this.offset += size;
      }
    } finally {
      closeSync(file);
    }
    const data = Buffer.concat(chunks);
    const end = data.lastIndexOf(0x0a) + 1;
    this.partial = data.subarray(end);
    return data.subarray(0, end).toString("utf8").split("\n").slice(0, -1).map(plainLine);
  }
}

/** Without colors and control characters, which a program writes for a terminal. */
function plainLine(line: string): string {
  return (
    line
      // biome-ignore lint/suspicious/noControlCharactersInRegex: this removes terminal control sequences
      .replace(/\u001b\[[0-?]*[ -/]*[@-~]/gu, "")
      // biome-ignore lint/suspicious/noControlCharactersInRegex: and the remaining control characters
      .replace(/[\u0000-\u0008\u000b-\u001f\u007f]/gu, "")
  );
}
