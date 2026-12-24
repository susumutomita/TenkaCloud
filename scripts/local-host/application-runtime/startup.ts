import type { ApplicationSettings } from "./definition";
import { type ApplicationProcess, type Exit, LineReader, type ProcessActivity } from "./process";
import { type CdkOutput, cdkOutput, cdkProjects } from "./source";
import { type ApplicationStack, deployed, failed } from "./stacks";

const MAX_QUOTE = 500;
const MAX_PROGRESS_LINE = 200;
/** A server that only waits uses far less of one processor; a build uses far more. */
const IDLE_CPU_SHARE = 0.1;
/** `ps` counts whole seconds on Linux. */
const CPU_TOLERANCE_MS = 1_000;

export interface StartupTiming {
  readonly pollMs: number;
  /** How long nothing may change before an application counts as only waiting. */
  readonly settleMs: number;
}

export interface StartedApplication {
  readonly stacks: readonly ApplicationStack[];
  readonly regions: readonly string[];
  /** Output lines that the organizer shares, by label. */
  readonly shared: Readonly<Record<string, string>>;
}

/** Follows one start until the application is ready, or says what is wrong. */
export class Startup {
  private readonly lines: LineReader;
  private readonly shared: Record<string, string> = {};
  private readonly deadline: number;
  private last = "";
  private announced = false;
  private quiet = { since: Date.now(), present: "", cpuMs: 0 };
  private stacks: readonly ApplicationStack[] = [];
  private cdk: CdkOutput = { stacks: [], working: false };
  private readonly usesCdk: boolean;

  constructor(
    private readonly process: ApplicationProcess,
    private readonly application: ApplicationSettings,
    private readonly listStacks: (
      regions: readonly string[],
    ) => Promise<readonly ApplicationStack[]>,
    private readonly timing: StartupTiming,
    /** CDK output from before this start belongs to another one. */
    private readonly since: number,
  ) {
    this.lines = new LineReader(process.log);
    this.usesCdk = cdkProjects(application.directory).length > 0;
    this.deadline = Date.now() + application.startTimeoutMinutes * 60_000;
  }

  /** One line for the organizer: how many stacks are deployed, and the application's own words. */
  get progress(): string {
    const { done, total } = this.count;
    // The application's own output says how many there will be, once it is written.
    const stacks = this.cdk.stacks.length ? `${done} / ${total} stacks. ` : "";
    return `${stacks}${this.last.slice(0, MAX_PROGRESS_LINE)}`;
  }

  private get count() {
    const all = new Set([...this.cdk.stacks, ...this.stacks].map((stack) => stack.name));
    return { done: this.stacks.filter(deployed).length, total: all.size };
  }

  private get missing(): readonly string[] {
    const done = new Set(this.stacks.filter(deployed).map((stack) => stack.name));
    return this.cdk.stacks.map((stack) => stack.name).filter((name) => !done.has(name));
  }

  private get regions(): readonly string[] {
    return [...new Set(this.cdk.stacks.flatMap((stack) => stack.region ?? []))];
  }

  /** Reads what is new. Undefined means that the application is still starting. */
  async look(exit: Exit | undefined): Promise<StartedApplication | undefined> {
    const lines = this.readLines();
    if (exit) throw new Error(this.endedText(exit));
    this.cdk = cdkOutput(this.application.directory, this.since);
    // The simulator is not reachable yet, or no longer; the application's own end decides then.
    this.stacks = await this.listStacks(this.regions).catch(() => []);
    this.noteActivity(lines > 0, await this.process.activity());
    if (this.application.ready ? this.announced : this.onlyWaits()) {
      const { stacks, regions, shared } = this;
      return { stacks, regions, shared };
    }
    if (Date.now() >= this.deadline) throw new Error(this.lateText());
    return undefined;
  }

  private readLines(): number {
    const lines = this.lines.read();
    const { ready, share } = this.application;
    for (const line of lines.map((text) => text.trim()).filter(Boolean)) {
      this.last = line;
      if (ready && line.includes(ready)) this.announced = true;
      for (const { label, line: text } of share) if (line.includes(text)) this.shared[label] = line;
    }
    return lines.length;
  }

  /** Anything that a command does while it still works restarts the quiet time. */
  private noteActivity(wrote: boolean, { members, cpuMs }: ProcessActivity): void {
    const now = Date.now();
    const present = `${members} ${this.stacks.map((stack) => stack.status).join(" ")}`;
    const allowed = (now - this.quiet.since) * IDLE_CPU_SHARE + CPU_TOLERANCE_MS;
    const busy = cpuMs - this.quiet.cpuMs > allowed;
    if (wrote || busy || this.cdk.working || present !== this.quiet.present)
      this.quiet = { since: now, present, cpuMs };
  }

  /**
   * Nothing happened for a while, and every stack is deployed, those of the application's own
   * CDK output included. Without that output it is not known yet which stacks are to come.
   */
  private onlyWaits(): boolean {
    if (Date.now() - this.quiet.since < this.timing.settleMs) return false;
    const broken = this.stacks.find(failed);
    if (broken) throw new Error(`The stack ${broken.name} is ${broken.status}. ${this.logText()}`);
    if (this.usesCdk && this.cdk.stacks.length === 0) return false;
    return this.stacks.length > 0 && this.stacks.every(deployed) && this.missing.length === 0;
  }

  private get command(): string {
    return `"${this.application.command.join(" ")}"`;
  }

  private logText(): string {
    return `Last output: ${this.last.slice(0, MAX_QUOTE) || "none"} Complete output: ${this.process.log}`;
  }

  private endedText({ code, signal }: Exit): string {
    const end = signal ? `on ${signal}` : `with exit code ${code}`;
    return `${this.command} ended ${end} before the application was ready. It must keep running while the application is used. ${this.logText()}`;
  }

  private lateText(): string {
    const { done, total } = this.count;
    let missing = this.missing.length ? `; missing: ${this.missing.join(", ")}` : "";
    if (this.usesCdk && !this.cdk.stacks.length)
      missing = "; its CDK programs wrote no output inside the application";
    return `${this.command} was not ready after ${this.application.startTimeoutMinutes} minutes (${done} of ${total} stacks deployed${missing}). In application.json, name the text of its last start message in "ready", or raise "startTimeoutMinutes". ${this.logText()}`;
  }
}
