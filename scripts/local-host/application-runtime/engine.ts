import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import type { VerifyResult } from "../container/verify-client";
import {
  type DeploymentLogPage,
  type DeploymentLogPageOptions,
  deploymentLogCursor,
  deploymentLogPage,
  deploymentLogView,
} from "../deployment-logs";
import { HostError, type Job, type Problem } from "../model";
import {
  type ApplicationSettings,
  applicationDefinition,
  loadApplicationProblem,
  SINGLE_CHECK,
} from "./definition";
import { applicationProblemDirectory, describeApplication } from "./draft";
import { judge } from "./judge";
import { ApplicationProcess, type Exit } from "./process";
import { type ApplicationStack, ApplicationStacks } from "./stacks";
import { type StartedApplication, Startup } from "./startup";

const run = promisify(execFile);

/** The label under which participants find the simulator's own way into the application. */
const BROWSER_LABEL = "Open the application (run in a terminal)";

const TIMING = {
  pollMs: 1_000,
  settleMs: 20_000,
  watchMs: 5_000,
};

interface Unit {
  readonly kind: "application";
  /** Distinguishes this application's environments that run at the same time. */
  readonly slot: number;
  readonly environment: Readonly<Record<string, string>>;
}

function unitOf(job: Job): Unit {
  if (!job.unit) throw new HostError(409, "This environment has no running application.");
  const unit = JSON.parse(job.unit) as Unit;
  if (unit.kind !== "application") throw new Error("Not an application environment.");
  return unit;
}

/** What a started application offers; kept beside its process so a restarted host has it too. */
interface Ready {
  readonly access: Readonly<Record<string, string>>;
  readonly regions: readonly string[];
}

interface Running extends Ready {
  readonly process: ApplicationProcess;
}

export interface ApplicationEngineOptions {
  readonly dataDirectory: string;
  /** Problem directories, or applications that become a draft problem. */
  readonly paths: readonly string[];
  /** The simulator that applications get; without it they use the one that they find. */
  readonly simulatorBinary?: string;
  readonly log?: (line: string) => void;
  readonly timing?: Partial<typeof TIMING>;
}

async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  await new Promise((resolve) => server.close(resolve));
  if (!address || typeof address === "string") throw new Error("No free port was found.");
  return address.port;
}

/**
 * Removes the containers, networks and volumes of one Compose project. The project name is this
 * host's own, so containers that the organizer started by hand are never touched.
 */
async function removeContainers(project: string): Promise<void> {
  const label = `label=com.docker.compose.project=${project}`;
  try {
    const { stdout } = await run("docker", ["ps", "--all", "--quiet", "--filter", label]);
    if (!stdout.trim()) return;
  } catch {
    // Without a container engine there is no container to remove.
    return;
  }
  await run("docker", ["compose", "-p", project, "down", "--volumes", "--remove-orphans"]);
}

/** The simulator's own way into the application, once a page is published. */
function browserCommand(sdkDirectory: string | undefined): string | undefined {
  if (!sdkDirectory) return undefined;
  const command = join(sdkDirectory, "open-browser");
  const pages = join(sdkDirectory, "browser-pages");
  return existsSync(command) && existsSync(pages) && readFileSync(pages, "utf8").trim()
    ? command
    : undefined;
}

/** Runs applications with their own start command and connects them to stacks, logs and checks. */
export class ApplicationEngine {
  private readonly problems: readonly Problem[];
  private readonly running = new Map<string, Running>();
  private readonly slots = new Map<string, { problemId: string; slot: number }>();
  private readonly progress = new Map<string, string>();
  private readonly log: (line: string) => void;
  private readonly timing: typeof TIMING;

  constructor(private readonly options: ApplicationEngineOptions) {
    this.log = options.log ?? console.log;
    this.timing = { ...TIMING, ...options.timing };
    const drafts = join(options.dataDirectory, "applications");
    this.problems = options.paths.map((path) => {
      const absolute = realpathSync(path);
      const { directory, created } = applicationProblemDirectory(absolute, drafts);
      if (directory !== absolute)
        this.log(
          `Application ${absolute}: ${describeApplication(absolute)}. ${created ? "Created" : "Using"} its problem in ${directory}; edit the text, points and checks there.`,
        );
      return loadApplicationProblem(directory);
    });
  }

  catalog(): readonly Problem[] {
    return this.problems;
  }

  /** What an organizer sees while the application starts. */
  progressOf(job: Job): string | undefined {
    return this.progress.get(job.jobId);
  }

  /** What participants get, while the application runs. */
  access(job: Job): Readonly<Record<string, string>> | undefined {
    return this.running.get(job.jobId)?.access;
  }

  private processOf(job: Job): ApplicationProcess {
    if (!/^[A-Za-z0-9_-]+$/u.test(job.jobId)) throw new Error("Unsafe runtime job ID.");
    return new ApplicationProcess(join(this.options.dataDirectory, "application-runs", job.jobId));
  }

  /** The lowest free one, so a later start finds the images that an earlier one built. */
  private claim(job: Job, instances: number): number {
    const used = new Set(
      [...this.slots]
        .filter(([jobId, claim]) => jobId !== job.jobId && claim.problemId === job.problemId)
        .map(([, claim]) => claim.slot),
    );
    if (used.size >= instances)
      throw new HostError(
        409,
        `This application runs at most ${instances} time(s) at once on this machine. Tear down another environment of it, or raise "instances" in its application.json.`,
      );
    let slot = 1;
    while (used.has(slot)) slot++;
    this.slots.set(job.jobId, { problemId: job.problemId, slot });
    return slot;
  }

  private async environment(
    job: Job,
    application: ApplicationSettings,
    slot: number,
  ): Promise<Record<string, string>> {
    const owner = createHash("sha256")
      .update(`${this.options.dataDirectory}\n${job.problemId}`)
      .digest("hex")
      .slice(0, 8);
    const name = `tenka-${owner}-${slot}`;
    const values: Record<string, string> = { COMPOSE_PROJECT_NAME: name };
    for (const [key, value] of Object.entries(application.environment))
      values[key] = value
        .replaceAll("{name}", name)
        .replaceAll("{port}", value.includes("{port}") ? String(await freePort()) : "");
    return values;
  }

  async start(job: Job, retain: (unit: string | null) => void): Promise<void> {
    const { application, problem } = applicationDefinition(job.definition);
    const slot = this.claim(job, application.instances);
    const process = this.processOf(job);
    try {
      const environment = await this.environment(job, application, slot);
      const unit: Unit = { kind: "application", slot, environment };
      await this.removeOwnContainers(unit);
      // Ownership is durable before the application can create anything.
      retain(JSON.stringify(unit));
      const since = Date.now() - 1_000;
      const { exited } = await process.launch({
        command: application.command,
        cwd: application.directory,
        environment,
        ...(this.options.simulatorBinary ? { simulatorBinary: this.options.simulatorBinary } : {}),
      });
      this.log(
        `${problem.problemId}: ${application.command.join(" ")} in ${application.directory}. Output: ${process.log}`,
      );
      const ready = await this.waitUntilReady(job, process, exited, application, since);
      process.markReady(ready);
      this.adopt(job, { process, ...ready }, exited);
    } catch (error) {
      await this.rollBack(job, process, retain, error);
    } finally {
      this.progress.delete(job.jobId);
    }
  }

  /** Nothing of a failed start may keep running; its output stays for the organizer. */
  private async rollBack(
    job: Job,
    process: ApplicationProcess,
    retain: (unit: string | null) => void,
    cause: unknown,
  ): Promise<never> {
    const reason = cause instanceof Error ? cause.message : String(cause);
    try {
      await process.stop();
      if (job.unit) await this.removeOwnContainers(unitOf(job));
    } catch (error) {
      throw new Error(
        `${reason} Stopping it also failed (${error instanceof Error ? error.message : String(error)}); the next start stops it first.`,
        { cause },
      );
    }
    this.slots.delete(job.jobId);
    retain(null);
    throw cause;
  }

  private async removeOwnContainers(unit: Unit): Promise<void> {
    const project = unit.environment.COMPOSE_PROJECT_NAME;
    if (project) await removeContainers(project);
  }

  private adopt(job: Job, started: Running, exited?: Promise<Exit>): void {
    this.running.set(job.jobId, started);
    void (exited ?? this.watch(started.process)).then(
      () => {
        if (this.running.get(job.jobId) !== started) return;
        this.running.delete(job.jobId);
        this.log(
          `${job.problemId}: the application ended by itself. Restart it in the host console. Output: ${started.process.log}`,
        );
      },
      (error: Error) => this.log(`${job.problemId}: ${error.message}`),
    );
  }

  /** A host that restarted is not the parent of the application, so it looks from time to time. */
  private async watch(process: ApplicationProcess): Promise<void> {
    while (await process.running()) await delay(this.timing.watchMs, undefined, { ref: false });
  }

  async recover(job: Job): Promise<void> {
    const { slot } = unitOf(job);
    this.slots.set(job.jobId, { problemId: job.problemId, slot });
    const process = this.processOf(job);
    const ready = process.ready() as Ready | undefined;
    if (!ready || !(await process.running()))
      throw new Error("The application does not run any more. Restart this environment.");
    this.adopt(job, { process, ...ready });
  }

  async stop(job: Job): Promise<void> {
    this.running.delete(job.jobId);
    const process = this.processOf(job);
    await process.stop();
    await this.removeOwnContainers(unitOf(job));
    rmSync(process.directory, { recursive: true, force: true });
    this.slots.delete(job.jobId);
  }

  /** Undefined for an application that does not use the simulator, or not yet. */
  private reader(process: ApplicationProcess): ApplicationStacks | undefined {
    const directory = process.sdkDirectory();
    return directory ? ApplicationStacks.open(directory) : undefined;
  }

  private async stacks(
    process: ApplicationProcess,
    regions: readonly string[],
  ): Promise<readonly ApplicationStack[]> {
    return (await this.reader(process)?.list(regions)) ?? [];
  }

  private async waitUntilReady(
    job: Job,
    process: ApplicationProcess,
    exited: Promise<Exit>,
    application: ApplicationSettings,
    since: number,
  ): Promise<Ready> {
    let exit: Exit | undefined;
    void exited
      .catch(() => ({ code: null, signal: null }))
      .then((value) => {
        exit = value;
      });
    const startup = new Startup(
      process,
      application,
      (regions) => this.stacks(process, regions),
      this.timing,
      since,
    );
    for (;;) {
      const started = await startup.look(exit);
      this.progress.set(job.jobId, startup.progress);
      if (started)
        return {
          regions: started.regions,
          access: this.accessOf(process, started, application),
        };
      await delay(this.timing.pollMs);
    }
  }

  private accessOf(
    process: ApplicationProcess,
    { stacks, shared }: StartedApplication,
    application: ApplicationSettings,
  ): Record<string, string> {
    const access: Record<string, string> = {};
    const browser = browserCommand(process.sdkDirectory());
    if (browser) access[BROWSER_LABEL] = browser;
    Object.assign(access, shared);
    for (const name of application.outputs) {
      const [stackName, key = ""] = name.split(".", 2);
      const value = stacks.find((stack) => stack.name === stackName)?.outputs[key];
      if (value === undefined)
        throw new Error(`The application has no stack output ${name}, which "outputs" names.`);
      access[name] = value;
    }
    return access;
  }

  /** Judges one answer against the application as it is now. */
  async verify(job: Job, submission: string, checkId = SINGLE_CHECK): Promise<VerifyResult> {
    const { application, problem } = applicationDefinition(job.definition);
    const started = this.running.get(job.jobId);
    const rule = application.checks[checkId];
    if (!started) throw new HostError(409, "This application is not running.", "not_running");
    if (!rule) throw new Error("This check has no judge.");
    const sdkDirectory = started.process.sdkDirectory();
    return judge(rule, submission, {
      problemDirectory: problem.problemDir,
      checkId,
      teamId: job.teamId,
      stacks: await this.stacks(started.process, started.regions),
      ...(sdkDirectory ? { sdkDirectory } : {}),
    });
  }

  /** The CloudFormation events of all stacks in one timeline, also while the application starts. */
  async deploymentLogs(
    job: Job,
    options: DeploymentLogPageOptions = {},
  ): Promise<DeploymentLogPage> {
    const none = { cursor: "", entries: [] };
    if (!job.unit) return none;
    const process = this.processOf(job);
    const reader = this.reader(process);
    if (!reader) return none;
    const regions = (process.ready() as Ready | undefined)?.regions ?? [];
    const view = deploymentLogView(await reader.events(await reader.list(regions)));
    let offset: number;
    try {
      offset = deploymentLogCursor(job.jobId, options.nextToken).offset;
      if (offset > view.entries.length) throw new Error("Past the end.");
    } catch {
      throw new HostError(400, "Invalid deployment log cursor.", "invalid_next_token");
    }
    return deploymentLogPage(job.jobId, view, offset, options.limit ?? 100);
  }
}
