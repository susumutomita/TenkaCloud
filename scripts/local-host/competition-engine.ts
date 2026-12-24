import { applicationDefinition } from "./application-runtime/definition";
import type { ApplicationEngine } from "./application-runtime/engine";
import { retiredAwsRuntime, type StackDefinition } from "./cloud-runtime-contract";
import type { CloudFormationEngine } from "./cloudformation-engine";
import type { ContainerProblem } from "./container/manifest";
import type { VerifyFn } from "./container/state";
import {
  coordinationCatalog,
  coordinationProblemView,
  LocalPluginLoader,
  noCoordinationSurface,
} from "./coordination-runtime";
import { DockerHostingEngine } from "./docker-engine";
import {
  type Context,
  type DefinitionKind,
  definitionKind,
  type EngineResult,
  HostError,
  type HostedEvent,
  isSolve,
  type Job,
  type Problem,
} from "./model";
import type { ParticipantAwsAccess } from "./participant-aws-access";
import { projectedScore } from "./score";
import {
  submissionCatalog,
  submissionDefinition,
  submissionProblemView,
  submitStudy,
} from "./submission-runtime";

function cannotPause(): HostError {
  return new HostError(409, "This environment cannot be paused. Tear it down instead.");
}

function problemKinds(event: HostedEvent): ReadonlyMap<string, DefinitionKind> {
  return new Map(
    event.problems.map((problem) => [problem.problemId, definitionKind(problem.definition)]),
  );
}

/** Kinds whose answers a verifier judges; they share one persisted progress snapshot. */
const VERIFIED: readonly DefinitionKind[] = ["compose", "application"];

/** Runtime dispatch only; cryptography and scoring rules belong to the catalog plugin. */
export class CompetitionEngine extends DockerHostingEngine {
  get hasAws(): boolean {
    return this.cloud !== undefined;
  }

  participantAwsAccess(args: {
    kind: ParticipantAwsAccess["kind"];
    job: Job;
    assertCurrent: () => void;
  }): Promise<ParticipantAwsAccess> {
    if (definitionKind(args.job.definition) !== "cloudformation")
      throw new HostError(409, "This environment has no AWS access.", "not_ready");
    return this.aws().participantAwsAccess(args);
  }

  private readonly battles: Problem[];
  private readonly submissions: readonly Problem[];
  private readonly loader: LocalPluginLoader;
  constructor(
    root: string,
    dataDirectory: string,
    /** False in a container: Docker Compose problems publish on a loopback it cannot reach. */
    private readonly dockerProblems = true,
    /** Present only when the host is connected to a Simulator. */
    private readonly cloud?: CloudFormationEngine,
    networkPool?: string,
    submissionCatalogPath?: string,
    competitionNetwork = false,
    readonly catalogWarnings: readonly string[] = [],
    /** Present only when the organizer named an application to run on this machine. */
    private readonly applications?: ApplicationEngine,
  ) {
    super(root, dataDirectory, networkPool, competitionNetwork);
    this.battles = coordinationCatalog(root);
    this.submissions = submissionCatalog(submissionCatalogPath);
    const ids = [
      ...(dockerProblems ? super.catalog() : []),
      ...this.battles,
      ...(cloud?.catalog() ?? []),
      ...this.submissions,
      ...(applications?.catalog() ?? []),
    ].map((problem) => problem.problemId);
    if (new Set(ids).size !== ids.length) throw new Error("Duplicate problem catalog identity.");
    this.loader = new LocalPluginLoader(dataDirectory);
  }
  disruptionAdapter() {
    return this.cloud?.disruptionAdapter();
  }
  requiresGuestReadiness(job: Job): boolean {
    return (
      definitionKind(job.definition) === "cloudformation" &&
      Boolean(this.cloud?.requiresGuestReadiness(job))
    );
  }
  uptimeProbe(job: Job) {
    return definitionKind(job.definition) === "cloudformation"
      ? this.cloud?.uptimeProbe(job)
      : undefined;
  }
  override catalog(): readonly Problem[] {
    return this.catalogEntries();
  }
  /** Complete compatibility registry; saved events execute their persisted definitions. */
  protected catalogEntries(): readonly Problem[] {
    return [
      ...(this.dockerProblems ? super.catalog() : []),
      ...this.battles,
      ...this.submissions,
      ...(this.cloud?.catalog() ?? []),
      ...(this.applications?.catalog() ?? []),
    ];
  }
  /** Decided by kind alone, so slot allocation still works for old cloud jobs without AWS. */
  requiresGateway(definition: string): boolean {
    const kind = definitionKind(definition);
    return (
      kind === "compose" ||
      (kind === "cloudformation" &&
        (JSON.parse(definition) as StackDefinition).webOutputKey !== undefined)
    );
  }
  coordinationPlugin(problem: Problem) {
    return this.loader.load(problem.definition);
  }
  override hostPorts(
    definition: string,
    offset: number,
    runtimePorts?: import("./runtime-ports").RuntimePorts,
  ): readonly number[] {
    return definitionKind(definition) === "compose"
      ? super.hostPorts(definition, offset, runtimePorts)
      : [];
  }
  override async start(job: Job, retain: (unit: string | null) => void): Promise<void> {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.start(job, retain);
    if (kind === "cloudformation") return this.aws().start(job, retain);
    if (kind === "application") return this.ownCommand().start(job, retain);
    if (kind === "submission") {
      submissionDefinition(job);
      retain(JSON.stringify({ kind, eventId: job.eventId, problemId: job.problemId }));
      return;
    }
    this.loader.load(job.definition);
    retain(
      JSON.stringify({ kind: "coordination", eventId: job.eventId, problemId: job.problemId }),
    );
  }
  override async recover(job: Job): Promise<void> {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.recover(job);
    if (kind === "cloudformation") return this.aws().recover(job);
    if (kind === "application") return this.ownCommand().recover(job);
    if (kind === "submission") {
      submissionDefinition(job);
      return;
    }
    this.loader.load(job.definition);
  }
  override async pause(job: Job): Promise<void> {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.pause(job);
    if (kind === "cloudformation") return this.aws().pause();
    if (kind === "application") throw cannotPause();
  }
  override async resume(job: Job): Promise<void> {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.resume(job);
    if (kind === "cloudformation") return this.aws().resume(job);
    if (kind === "application") throw cannotPause();
    if (kind === "submission") {
      submissionDefinition(job);
      return;
    }
    this.loader.load(job.definition);
  }
  override async stop(job: Job): Promise<void> {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.stop(job);
    if (kind === "cloudformation") return this.aws().stop(job);
    if (kind === "application") return this.ownCommand().stop(job);
    // Shared match state and scores survive a team's stop/restart/teardown.
  }
  override surface(job: Job): string {
    const kind = definitionKind(job.definition);
    if (kind === "compose") return super.surface(job);
    if (kind === "cloudformation") return this.aws().surface(job);
    return noCoordinationSurface();
  }
  override surfaces(job: Job): Readonly<Record<string, string>> {
    return definitionKind(job.definition) === "cloudformation"
      ? this.aws().surfaces(job)
      : super.surfaces(job);
  }
  override gatewayPolicy(job: Job): { applicationRoutes: boolean; deniedPaths: readonly string[] } {
    return definitionKind(job.definition) === "cloudformation"
      ? { applicationRoutes: true, deniedPaths: [] }
      : super.gatewayPolicy(job);
  }
  surfaceTransport(job: Job) {
    return definitionKind(job.definition) === "cloudformation"
      ? this.aws().surfaceTransport(job)
      : undefined;
  }
  startProgress(job: Job): string | undefined {
    return this.applications?.progressOf(job);
  }
  maximumInstances(definition: string): number | undefined {
    return definitionKind(definition) === "application"
      ? applicationDefinition(definition).application.instances
      : undefined;
  }
  private ownCommand(): ApplicationEngine {
    if (!this.applications)
      throw new HostError(
        409,
        "This environment runs an application of this machine. Start the host with the same --application option.",
      );
    return this.applications;
  }
  private aws(): CloudFormationEngine {
    if (!this.cloud) throw retiredAwsRuntime();
    return this.cloud;
  }
  private only(
    context: Context,
    kinds: ReadonlyMap<string, DefinitionKind>,
    selected: readonly DefinitionKind[],
  ): Context {
    const included = (problemId: string) => {
      const kind = kinds.get(problemId);
      return kind !== undefined && selected.includes(kind);
    };
    return {
      ...context,
      event: {
        ...context.event,
        problems: context.event.problems.filter((problem) => included(problem.problemId)),
      },
      jobs: context.jobs.filter((job) => included(job.problemId)),
    };
  }
  /** An application's links take the place of the ports that a container problem publishes. */
  protected override startedRuntime(job: Job): { problem: ContainerProblem } | undefined {
    if (definitionKind(job.definition) !== "application") return super.startedRuntime(job);
    const access = this.applications?.access(job);
    return (
      access && {
        problem: { ...applicationDefinition(job.definition).problem, challengeEndpoints: access },
      }
    );
  }
  protected override verifier(context: Context): VerifyFn {
    const container = super.verifier(context);
    return (url, submission, verifyContext, options) => {
      const job = context.jobs.find((entry) => entry.problemId === verifyContext.problemId);
      return job && definitionKind(job.definition) === "application"
        ? this.ownCommand().verify(job, submission, options?.checkpointId)
        : container(url, submission, verifyContext, options);
    };
  }
  /** The application's stack events; a failed read must not hide the problem itself. */
  private async withDeployLogs(problems: unknown[], context: Context): Promise<unknown[]> {
    return Promise.all(
      problems.map(async (entry) => {
        const problem = entry as { problemId: string };
        const job = context.jobs.find((candidate) => candidate.problemId === problem.problemId);
        if (!job?.unit || definitionKind(job.definition) !== "application") return entry;
        const deployLog = await this.deploymentLogs(context, job.jobId).catch(() => ({
          cursor: "",
          entries: [],
          error: "unavailable" as const,
        }));
        return { ...problem, deployLog };
      }),
    );
  }
  async deploymentLogs(
    context: Context,
    jobId: string,
    options?: import("./deployment-logs").DeploymentLogPageOptions,
  ) {
    const job = context.jobs.find((candidate) => candidate.jobId === jobId);
    if (!job)
      throw new HostError(403, "This environment does not belong to your team.", "unauthorized");
    const kind = definitionKind(job.definition);
    if (kind === "cloudformation") return this.aws().deploymentLogs(context, jobId, options);
    if (kind === "application") return this.ownCommand().deploymentLogs(job, options);
    return { cursor: "", entries: [] };
  }
  override async view(context: Context): Promise<Record<string, unknown>> {
    const kinds = problemKinds(context.event);
    const verified = this.only(context, kinds, VERIFIED);
    const base = verified.event.problems.length ? await super.view(verified) : { problems: [] };
    const battles = context.event.problems
      .filter((problem) => kinds.get(problem.problemId) === "coordination")
      .map((problem) => {
        const scores = context.team.scoreEvents.filter(
          (event) => event.problemId === problem.problemId && event.source === "coordination",
        );
        return coordinationProblemView(
          problem,
          scores.reduce((sum, event) => sum + event.points, 0),
          context.event.createdAt,
          scores
            .map((event) => event.occurredAt)
            .sort((left, right) => left.localeCompare(right))
            .at(-1),
        );
      });
    const submissions = context.event.problems
      .filter((problem) => kinds.get(problem.problemId) === "submission")
      .map((problem) => submissionProblemView(problem, context));
    const cloud = this.only(context, kinds, ["cloudformation"]);
    const stacks = cloud.event.problems.length ? await this.aws().view(cloud) : { problems: [] };
    return {
      ...base,
      ...(context.event.problems.every((problem) => problem.publicCatalog)
        ? { problemCatalog: context.event.problems.map((problem) => problem.publicCatalog) }
        : {}),
      problems: [
        ...(await this.withDeployLogs(base.problems as unknown[], context)),
        ...battles,
        ...submissions,
        ...(stacks.problems as unknown[]),
      ],
    };
  }
  /**
   * Docker rebuilds its own events and totals from its snapshot. Battle and cloud events live
   * only on the team, so they are added back or a Docker action would drop them.
   */
  private combined(
    result: EngineResult,
    context: Context,
    kinds: ReadonlyMap<string, DefinitionKind>,
  ): EngineResult {
    const kept = context.team.scoreEvents.filter((event) => {
      const kind = kinds.get(event.problemId);
      return (
        event.source === "gate_bonus" ||
        kind === "coordination" ||
        kind === "cloudformation" ||
        kind === "submission"
      );
    });
    const cloudSolves = new Set(
      kept
        .filter(
          (event) =>
            ["cloudformation", "submission"].includes(kinds.get(event.problemId) ?? "") &&
            isSolve(event),
        )
        .map((event) => event.problemId),
    );
    const scoreEvents = [...result.scoreEvents, ...kept].sort((a, b) =>
      b.occurredAt.localeCompare(a.occurredAt),
    );
    return {
      ...result,
      score: projectedScore(context.event, scoreEvents).total,
      completedProblems: result.completedProblems + cloudSolves.size,
      scoreEvents,
    };
  }
  override async submit(context: Context, body: Record<string, unknown>): Promise<EngineResult> {
    const kinds = problemKinds(context.event);
    if (kinds.get(String(body.problemId)) === "submission") return submitStudy(context, body);
    if (kinds.get(String(body.problemId)) === "cloudformation")
      return this.aws().submit(context, body);
    return this.combined(
      await super.submit(this.only(context, kinds, VERIFIED), body),
      context,
      kinds,
    );
  }
  override async hint(context: Context, problemId: string, hintId: string): Promise<EngineResult> {
    const kinds = problemKinds(context.event);
    if (kinds.get(problemId) === "submission")
      throw new HostError(404, "Submission problems have no platform hints.");
    if (kinds.get(problemId) === "cloudformation")
      return this.aws().hint(context, problemId, hintId);
    return this.combined(
      await super.hint(this.only(context, kinds, VERIFIED), problemId, hintId),
      context,
      kinds,
    );
  }
}
