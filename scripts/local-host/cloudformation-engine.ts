import {
  type FlagStackDefinition,
  retiredAwsRuntime,
  type StackDefinition,
  type StackDefinitionBase,
  type StackUnit,
  type UptimeStackDefinition,
  unitOf,
} from "./cloud-runtime-contract";

export type { StackUnit } from "./cloud-runtime-contract";

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  Capability,
  type CloudFormationClient,
  CreateStackCommand,
  DeleteStackCommand,
  DescribeStackEventsCommand,
  DescribeStacksCommand,
  type Stack,
} from "@aws-sdk/client-cloudformation";
import type { STSClient } from "@aws-sdk/client-sts";
import type { ParticipantProblemView, TargetAccessCapability } from "@tenkacloud/portal-contracts";
import {
  type ProblemDisruptionEntry,
  type ProblemEndpointSlot,
  type ProblemPhaseEntry,
  parseEndpointSlot,
  parseScoringMetadata,
  projectScore,
} from "@tenkacloud/problem-sdk/internal";
import { problemAuthorFields } from "../../packages/portal-contracts/src/problem-authors";
import { assumeRoleWithExternalId } from "../lib/assume-role";
import { buildParameterOverrides, generateRandomAlphanumeric } from "../lib/cfn-parameters";
import { flagMatches } from "../lib/flag-matches";
import type { ProbeFn } from "../lib/http-probe-client";
import { hintViews, parseEnglishOverlay, parseVerifyScoring } from "../lib/problem-presentation";
import {
  catalogMetadata,
  type Revision,
  selectedCatalogSnapshots,
} from "../problem-pack/catalog-read";
import { AwsDisruptionAdapter, type AwsDisruptionClients } from "./aws-disruption-adapter";
import { publicCatalogEntry } from "./catalog-projection";
import {
  type DeploymentLogPage,
  type DeploymentLogPageOptions,
  deploymentLogCursor,
  deploymentLogPage,
  deploymentLogView,
} from "./deployment-logs";
import type { DisruptionAdapter, DisruptionTarget } from "./disruption-model";
import {
  type AwsTarget,
  type Context,
  type EngineResult,
  HostError,
  isSolve,
  type Job,
  organizerProblemContent,
  type Problem,
  type RuntimeEngine,
  type ScoreEvent,
  type Team,
} from "./model";
import {
  type ParticipantAwsAccess,
  type ParticipantAwsClients,
  participantAwsAccess,
} from "./participant-aws-access";
import { projectedScore } from "./score";
import {
  authorityBinding,
  authorityUnavailable,
  guardAuthorityClient,
  type SimulatorAuthority,
  sameAuthority,
} from "./simulator-authority";
import type { SimulatorBattle } from "./simulator-battle";
import { SIMULATOR_ACCOUNT, SIMULATOR_COMMAND_ROLE } from "./simulator-bootstrap";
import { FIRST_REQUEST_TIMEOUT_MS, type SimulatorWeb, stageAddress } from "./simulator-web";
import { skillCatalog } from "./skill-catalog";

/** Short-lived credentials for the team's competitor role; the SDK refreshes them near expiry. */
export type CredentialsProvider = () => Promise<{
  accessKeyId: string;
  secretAccessKey: string;
  sessionToken?: string;
  expiration?: Date;
}>;

function isFlagStackDefinition(definition: StackDefinition): definition is FlagStackDefinition {
  return definition.scoring.kind === "flag";
}

export interface CloudFormationEngineOptions extends ParticipantAwsClients {
  readonly simulatorAuthority?: SimulatorAuthority;
  /** Every routed engine must share this exact resolver function object; returns whole connections. */
  readonly simulatorAuthorityEngine?: (
    binding: SimulatorAuthority,
  ) => CloudFormationEngine | undefined;
  readonly region: string;
  /** Every connection has one: local hosting deploys to a Simulator, never to a real AWS account. */
  readonly simulatorEndpoint: string;
  /** Signing services the connected Simulator's native SDK sessions accept (its capability document). */
  readonly simulatorServices?: readonly string[];
  /** The Simulator Console opens a server (EC2 instance) for Session Manager. */
  readonly simulatorInstanceConsole?: boolean;
  /** Present only when the connected Simulator reports a configured Battle VM runtime. */
  readonly simulatorBattle?: SimulatorBattle;
  /** Reaches a deployed API Gateway page, for problems whose participants open one. */
  readonly simulatorWeb?: SimulatorWeb;
  readonly ssm: AwsDisruptionClients["ssm"];
  /** The host's ExternalId. Every competitor role requires it (`competitor-bootstrap.yaml`). */
  readonly externalId: string;
  /** The account the host runs as. Problem templates trust it for participant access. */
  readonly operatorAccountId: () => Promise<string>;
  readonly sts: Pick<STSClient, "send">;
  readonly cloudFormation: (
    credentials: CredentialsProvider,
    region: string,
  ) => Pick<CloudFormationClient, "send">;
  readonly team: (job: Job) => Team;
  readonly sleep: (milliseconds: number) => Promise<void>;
  readonly pollIntervalMs: number;
  readonly timeoutMs: number;
  readonly generateToken?: () => string;
}

const EXTERNAL_ID_PATTERN = /^[A-Za-z0-9_=,.@:/-]{16,128}$/u;

/** Reviewed list: extending it requires reviewing the template's cost and blast radius. */
const REVIEWED_STACK_PROBLEMS: readonly {
  readonly problemId: string;
  readonly folder: "challenges" | "battles";
  readonly scoring: "flag" | "uptime-flat";
  /** Native SDK services participants call directly, beyond the CloudFormation/STS/SSM baseline. */
  readonly simulatorServices?: readonly string[];
  /** Needs the Simulator's configured Battle VM runtime (a real guest, probes and terminal). */
  readonly simulatorBattle?: true;
  /** The stack output with the API Gateway page that participants open. */
  readonly webOutputKey?: string;
}[] = [
  { problemId: "hello-world", folder: "challenges", scoring: "flag" },
  // One VPC, one t3.micro guest running nginx and Python; the unchanged rehearsal passes on the
  // Simulator's VM runtime (TenkaCloudSimulator test/battle).
  {
    problemId: "hello-world-battle",
    folder: "battles",
    scoring: "uptime-flat",
    simulatorBattle: true,
  },
  // One Python Lambda, two IAM roles and three SSM Standard parameters; no network endpoint.
  {
    problemId: "lambda-settings-viewer",
    folder: "challenges",
    scoring: "flag",
    simulatorServices: ["lambda"],
  },
  // One Python Lambda behind one throttled API Gateway address, and two IAM roles. No VPC, server
  // or database; the function reads one optional SSM parameter that only an organizer can create.
  { problemId: "kintone-aruaru", folder: "challenges", scoring: "flag", webOutputKey: "PlayUrl" },
];

/** What the connected Simulator offers; a reviewed problem stays hidden without what it needs. */
interface SimulatorSupport {
  readonly simulatorServices?: readonly string[];
  readonly simulatorBattle?: unknown;
  readonly simulatorWeb?: unknown;
}

/**
 * Simulator support requires an unchanged-problem rehearsal, not just catalog discovery, and a
 * connected Simulator whose native SDK sessions accept every service the participant must call.
 */
function simulatorProblemSupported(problemId: string, support: SimulatorSupport): boolean {
  return REVIEWED_STACK_PROBLEMS.some(
    (entry) =>
      entry.problemId === problemId &&
      (!entry.simulatorBattle || Boolean(support.simulatorBattle)) &&
      (!entry.webOutputKey || Boolean(support.simulatorWeb)) &&
      (entry.simulatorServices ?? []).every((service) =>
        support.simulatorServices?.includes(service),
      ),
  );
}

function isSimulatorBattleProblem(problemId: string): boolean {
  return REVIEWED_STACK_PROBLEMS.some(
    (entry) => entry.problemId === problemId && entry.simulatorBattle,
  );
}

function simulatorAccessCapabilities(
  problemId: string,
  support: SimulatorSupport,
  consoleReady: boolean,
): readonly TargetAccessCapability[] {
  if (!simulatorProblemSupported(problemId, support)) return [];
  // A Simulator without a Console page for this problem gives CLI access only; the Portal says why.
  if (consoleReady) return ["console", "cli-credentials"] as const;
  return ["cli-credentials"] as const;
}

interface StackMetadata {
  skillEvidence?: unknown;
  authors?: unknown;
  name: string;
  description?: string;
  learningGoals?: string[];
  instructions: string;
  cfnTemplate: string;
  cfnParameters?: Record<string, string>;
  scoring: unknown;
  endpoints?: unknown;
  disruptions?: ProblemDisruptionEntry[];
  phases?: ProblemPhaseEntry[];
  i18n?: { en?: Record<string, unknown> };
}

function flagStackDefinition(
  base: StackDefinitionBase,
  metadata: StackMetadata,
  hintById: ReadonlyMap<string, string>,
): FlagStackDefinition {
  const scoring = metadata.scoring as { kind?: unknown; flagOutputKey?: unknown };
  if (scoring.kind !== "flag" || typeof scoring.flagOutputKey !== "string")
    throw new Error(`${base.problemId}'s scoring contract changed; review cloud hosting support.`);
  const { points, wrongAnswerPenalty, hints, hintReveal } = parseVerifyScoring(
    metadata.scoring as Parameters<typeof parseVerifyScoring>[0],
    hintById,
  );
  return {
    ...base,
    flagOutputKey: scoring.flagOutputKey,
    scoring: {
      kind: "flag",
      points,
      wrongAnswerPenalty,
      hints,
      ...(hintReveal ? { hintReveal } : {}),
    },
  };
}

function uptimeStackDefinition(
  base: StackDefinitionBase,
  metadata: StackMetadata,
): UptimeStackDefinition {
  const scoring = parseScoringMetadata(metadata.scoring);
  if (scoring?.kind !== "uptime-flat" || !Array.isArray(metadata.endpoints))
    throw new Error(`${base.problemId}'s uptime contract changed; review cloud hosting support.`);
  const endpoints = metadata.endpoints.map(parseEndpointSlot);
  if (
    endpoints.some((slot) => !slot) ||
    endpoints.length !== 2 ||
    endpoints[0]?.slot !== "frontend" ||
    endpoints[1]?.slot !== "api" ||
    scoring.endpoints.length !== endpoints.length ||
    scoring.endpoints.some((endpoint, index) => endpoint.slot !== endpoints[index]?.slot)
  )
    throw new Error(
      `${base.problemId}'s required endpoint slots changed; review cloud hosting support.`,
    );
  return {
    ...base,
    endpoints: endpoints.filter((slot): slot is ProblemEndpointSlot => slot !== undefined),
    scoring: { ...scoring, kind: "uptime-flat" },
    hostHintOutputKey: "Ec2HostHint",
  };
}

function stackProblem(
  repositoryRoot: string,
  entry: (typeof REVIEWED_STACK_PROBLEMS)[number],
  source: Revision,
): Problem {
  const { problemId, folder, scoring, webOutputKey } = entry;
  const directory = join(repositoryRoot, folder, problemId);
  const metadata = catalogMetadata(
    JSON.parse(readFileSync(join(directory, "metadata.json"), "utf8")),
  ) as unknown as StackMetadata;
  const overlay = parseEnglishOverlay(metadata.i18n);
  // Picked, not filtered: the author-only description never reaches participants.
  const english = {
    ...(overlay.text?.name ? { name: overlay.text.name } : {}),
    ...(overlay.text?.instructions ? { instructions: overlay.text.instructions } : {}),
  };
  const base: StackDefinitionBase = {
    kind: "cloudformation",
    source,
    problemId,
    templateBody: readFileSync(join(directory, metadata.cfnTemplate), "utf8"),
    cfnParameters: metadata.cfnParameters ?? {},
    name: metadata.name,
    ...problemAuthorFields(metadata.authors),
    instructions: metadata.instructions,
    ...(Object.keys(english).length > 0 ? { english } : {}),
    disruptions: metadata.disruptions ?? [],
    phases: metadata.phases ?? [],
    ...(webOutputKey ? { webOutputKey } : {}),
    ...(problemId === "hello-world" ? { scoreFloor: 0 } : {}),
  };
  const definition: StackDefinition =
    scoring === "flag"
      ? flagStackDefinition(base, metadata, overlay.hintById)
      : uptimeStackDefinition(base, metadata);
  return {
    problemId,
    name: metadata.name,
    definition: JSON.stringify(definition),
    publicCatalog: publicCatalogEntry(metadata as unknown as Record<string, unknown>, directory),
    skillCatalog: skillCatalog(metadata, JSON.stringify(definition)),
    organizerContent: organizerProblemContent(metadata),
    runtime: "cloudformation",
  };
}

export function cloudFormationCatalog(
  repositoryRoot: string,
  options: SimulatorSupport = {},
): Problem[] {
  return selectedCatalogSnapshots(repositoryRoot).flatMap(({ problemRoot: catalog, revision }) =>
    REVIEWED_STACK_PROBLEMS.filter(
      ({ folder, problemId }) =>
        simulatorProblemSupported(problemId, options) &&
        existsSync(join(catalog, folder, problemId, "metadata.json")),
    ).map((entry) => stackProblem(catalog, entry, revision)),
  );
}

export class CloudFormationEngine implements RuntimeEngine {
  readonly hasAws = true;

  private authorityEngine(binding: SimulatorAuthority | undefined): CloudFormationEngine {
    if (
      sameAuthority(binding, this.options.simulatorAuthority) &&
      !this.options.simulatorAuthorityEngine
    )
      return this;
    const engine = binding && this.options.simulatorAuthorityEngine?.(binding);
    if (
      !engine ||
      engine.options.simulatorAuthorityEngine !== this.options.simulatorAuthorityEngine ||
      !sameAuthority(binding, engine.options.simulatorAuthority)
    )
      throw authorityUnavailable();
    return engine;
  }

  private jobEngine(job: Job): CloudFormationEngine {
    const team = this.options.team(job);
    if (team.teamId !== job.teamId || team.eventId !== job.eventId) throw authorityUnavailable();
    const selected = authorityBinding(team.aws?.simulatorAuthority);
    let retained = selected;
    if (job.unit) {
      try {
        retained = authorityBinding(unitOf(job)?.simulatorAuthority);
      } catch (error) {
        if (error instanceof SyntaxError) throw authorityUnavailable();
        throw error;
      }
    }
    if (!sameAuthority(selected, retained)) throw authorityUnavailable();
    this.assertSimulatorAccount(job, team);
    return this.authorityEngine(retained);
  }

  /**
   * The Simulator has one account, so a job from any other one is a real stack saved by an older
   * revision. The Simulator would report that stack as already deleted, and teardown would then
   * drop the only record of it.
   */
  private assertSimulatorAccount(job: Job, team: Team): void {
    // A damaged unit may name no account; the team it belongs to still does.
    const accountId = (job.unit ? unitOf(job)?.accountId : undefined) ?? team.aws?.accountId;
    if (accountId !== undefined && accountId !== SIMULATOR_ACCOUNT) throw retiredAwsRuntime();
  }

  private targetAdapter(target: DisruptionTarget): AwsDisruptionAdapter | undefined {
    try {
      const engine = this.authorityEngine(authorityBinding(target.simulatorAuthority));
      return engine.directDisruptionAdapter();
    } catch (error) {
      if (error instanceof HostError) return undefined;
      throw error;
    }
  }

  async participantAwsAccess(args: {
    kind: ParticipantAwsAccess["kind"];
    job: Job;
    assertCurrent: () => void;
  }): Promise<ParticipantAwsAccess> {
    const engine = this.jobEngine(args.job);
    if (engine !== this) return engine.participantAwsAccess(args);
    this.assertSimulatorSupport(args.job);
    return participantAwsAccess({
      ...args,
      assertCurrent: () => {
        args.assertCurrent();
        if (this.jobEngine(args.job) !== this) throw authorityUnavailable();
      },
      team: this.options.team(args.job),
      externalId: this.options.externalId,
      clients: this.options,
      endpointUrl: this.options.simulatorEndpoint,
    });
  }

  private readonly problems: readonly Problem[];

  constructor(
    repositoryRoot: string,
    private readonly options: CloudFormationEngineOptions,
  ) {
    const binding = authorityBinding(options.simulatorAuthority);
    this.options = {
      ...options,
      ...(binding ? { simulatorAuthority: Object.freeze(binding) } : {}),
    };
    if (!EXTERNAL_ID_PATTERN.test(options.externalId))
      throw new Error("The host ExternalId must be 16–128 characters of [A-Za-z0-9_=,.@:/-].");
    this.problems = cloudFormationCatalog(repositoryRoot, options);
  }

  private assertSimulatorSupport(job: Job): void {
    const definition = JSON.parse(job.definition) as StackDefinition;
    if (
      job.problemId !== definition.problemId ||
      !simulatorProblemSupported(definition.problemId, this.options)
    )
      throw new HostError(
        409,
        "This AWS problem is unavailable in simulator mode. Only problems reviewed for the Simulator can be deployed there.",
        "simulator_problem_unsupported",
      );
  }

  disruptionAdapter(): DisruptionAdapter {
    // Legacy capability refusal still happens at adapter construction.
    this.directDisruptionAdapter();
    return {
      submit: async (args) => {
        const adapter = this.targetAdapter(args.target);
        return adapter
          ? adapter.submit(args)
          : { kind: "rejected", reason: authorityUnavailable().message };
      },
      observe: async (args) => {
        const adapter = this.targetAdapter(args.target);
        return adapter
          ? adapter.observe(args)
          : { kind: "unknown", reason: authorityUnavailable().message };
      },
      discover: async (args) => {
        const adapter = this.targetAdapter(args.target);
        return adapter
          ? adapter.discover(args)
          : { kind: "unknown", reason: authorityUnavailable().message };
      },
    };
  }

  private directDisruptionAdapter(): AwsDisruptionAdapter {
    // A Simulator Battle runtime runs the catalog's SSM command through the bootstrap's separate
    // command role, scoped by instance tags to Battle guests; deploy roles hold no command rights.
    const commandRole = this.options.simulatorBattle
      ? `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/${SIMULATOR_COMMAND_ROLE}`
      : undefined;
    return new AwsDisruptionAdapter(
      { sts: this.options.sts, ssm: this.options.ssm },
      this.options.externalId,
      commandRole
        ? undefined
        : "AWS disruptions are unavailable in simulator mode. Retained operations require recovery in their original supported hosting mode.",
      commandRole,
      this.options.simulatorAuthority,
      () => {
        if (this.authorityEngine(this.options.simulatorAuthority) !== this)
          throw authorityUnavailable();
      },
    );
  }

  catalog(): readonly Problem[] {
    return this.problems;
  }

  requiresGateway(definition: string): boolean {
    const { webOutputKey } = JSON.parse(definition) as StackDefinition;
    return webOutputKey !== undefined;
  }

  hostPorts(): readonly number[] {
    return [];
  }

  async start(job: Job, retain: (unit: string | null) => void): Promise<void> {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.start(job, retain);
    this.assertSimulatorSupport(job);
    const definition = JSON.parse(job.definition) as StackDefinition;
    const team = this.options.team(job);
    const aws = awsTargetOf(team);
    // A job gets its own names even when another event uses the same team account and slug.
    const namePrefix = `tc-${definition.problemId}-${team.internalSlug}-${job.jobId.slice(-12).toLowerCase()}`;
    const unit: StackUnit = {
      kind: "cloudformation",
      ...(this.options.simulatorAuthority
        ? { simulatorAuthority: this.options.simulatorAuthority }
        : {}),
      accountId: aws.accountId,
      roleArn: `arn:aws:iam::${aws.accountId}:role/${aws.roleName}`,
      region: this.options.region,
      stackName: namePrefix,
    };
    retain(JSON.stringify(unit));
    const client = this.client(unit, job);
    const created = await client.send(
      new CreateStackCommand({
        StackName: unit.stackName,
        TemplateBody: definition.templateBody,
        Parameters: buildParameterOverrides({
          cfnParameters: definition.cfnParameters,
          namePrefix,
          tenkaCloudAccountId: await this.options.operatorAccountId(),
          externalId: job.jobId,
          generateToken: this.options.generateToken ?? (() => generateRandomAlphanumeric()),
          templateBody: definition.templateBody,
        }),
        Capabilities: [Capability.CAPABILITY_NAMED_IAM],
        Tags: [{ Key: "tenkacloud:job", Value: job.jobId }],
      }),
    );
    unit.stackId = created.StackId;
    retain(JSON.stringify(unit));
    const stack = await this.settle(client, unit, job.jobId, "CREATE_COMPLETE");
    unit.outputs = Object.fromEntries(
      (stack?.Outputs ?? []).map((output) => [output.OutputKey ?? "", output.OutputValue ?? ""]),
    );
    unit.stackId ??= stack?.StackId;
    retain(JSON.stringify(unit));
    if (!isFlagStackDefinition(definition)) {
      if (!unit.outputs.Ec2HostHint || !unit.outputs.InstanceId)
        throw new Error("The uptime stack did not return its EC2 host and instance outputs.");
    } else if (!unit.outputs[definition.flagOutputKey]?.trim()) {
      throw new Error(`Stack ${unit.stackName} has no ${definition.flagOutputKey} flag output.`);
    }
    await this.assertPageOpens(definition, unit);
  }

  /**
   * An environment is ready only once its page answers. This also spends the Simulator's slow first
   * call before a participant arrives.
   */
  private async assertPageOpens(definition: StackDefinition, unit: StackUnit): Promise<void> {
    const web = this.options.simulatorWeb;
    if (!definition.webOutputKey || !web) return;
    const address = stageAddress(unit.outputs?.[definition.webOutputKey], unit.region);
    const page = await web(address, { method: "GET" }, FIRST_REQUEST_TIMEOUT_MS);
    if (page.status !== 200)
      throw new Error(
        `Stack ${unit.stackName} was created, but its page answered HTTP ${String(page.status)}.`,
      );
  }

  async recover(job: Job): Promise<void> {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.recover(job);
    const unit = unitOf(job);
    const stack = await this.describe(this.client(unit, job), unit, job.jobId);
    if (stack?.StackStatus !== "CREATE_COMPLETE")
      throw new Error(`Stack ${unit.stackName} is ${stack?.StackStatus ?? "gone"}.`);
    const definition = JSON.parse(job.definition) as StackDefinition;
    if (!isFlagStackDefinition(definition)) {
      if (!unit.outputs?.Ec2HostHint || !unit.outputs.InstanceId)
        throw new Error("The uptime stack has no retained EC2 host and instance outputs.");
    } else if (!unit.outputs?.[definition.flagOutputKey]?.trim()) {
      throw new Error(
        `Stack ${unit.stackName} has no retained ${definition.flagOutputKey} flag output.`,
      );
    }
    await this.assertPageOpens(definition, unit);
  }

  /** The Simulator Battle probe for an uptime job; undefined keeps the public HTTP probe. */
  private battleRuntime(job: Job): SimulatorBattle | undefined {
    if (!this.options.simulatorBattle) return undefined;
    const definition = JSON.parse(job.definition) as StackDefinition;
    if (isFlagStackDefinition(definition) || !isSimulatorBattleProblem(definition.problemId))
      return undefined;
    return this.options.simulatorBattle;
  }

  requiresGuestReadiness(job: Job): boolean {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.requiresGuestReadiness(job);
    return Boolean(this.battleRuntime(job));
  }

  uptimeProbe(job: Job): ProbeFn | undefined {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.uptimeProbe(job);
    const assertCurrent = () => {
      if (this.jobEngine(job) !== this) throw authorityUnavailable();
    };
    const probe = this.battleRuntime(job)?.probe(job, assertCurrent);
    return (
      probe &&
      (async (url, options) => {
        assertCurrent();
        const result = await probe(url, options);
        assertCurrent();
        return result;
      })
    );
  }

  async stop(job: Job): Promise<void> {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.stop(job);
    const unit = unitOf(job);
    const client = this.client(unit, job);
    const stack = await this.describe(client, unit, job.jobId);
    if (!stack) return;
    // Describe may await while the retained authority is removed or replaced. Seal is a new
    // operator request, so admit it only after rechecking the current binding.
    if (this.jobEngine(job) !== this) throw authorityUnavailable();
    const battle = this.battleRuntime(job);
    if (battle) {
      // Stop new probe admissions first. A failed seal is reported; deletion still releases the
      // guest, which is the stronger cleanup.
      await battle.seal(job).catch((error: unknown) => {
        console.error(
          `Simulator Battle seal for job ${job.jobId} failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      });
    }
    if (!stack.StackId) throw new Error(`Stack ${unit.stackName} has no ID; refusing deletion.`);
    unit.stackId = stack.StackId;
    await client.send(new DeleteStackCommand({ StackName: stack.StackId }));
    await this.settle(client, unit, job.jobId, "DELETE_COMPLETE");
  }

  async pause(): Promise<void> {
    throw new HostError(409, "A cloud environment cannot be paused. Tear it down instead.");
  }

  async resume(job: Job): Promise<void> {
    await this.recover(job);
  }

  /**
   * The page of a problem that has one, on the Simulator's own origin. Any other stack has nothing
   * to relay; its participants open the Console through `participantAwsAccess`.
   */
  surface(job: Job): string {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.surface(job);
    const { webOutputKey } = JSON.parse(job.definition) as StackDefinition;
    if (!webOutputKey)
      throw new HostError(
        409,
        "AWS console access is unavailable in simulator mode.",
        "console_unavailable",
      );
    this.assertSimulatorSupport(job);
    const unit = unitOf(job);
    const { path } = stageAddress(unit.outputs?.[webOutputKey], unit.region);
    return new URL(path, this.options.simulatorEndpoint).href;
  }

  /** The one link participants get, under the name of the output it replaces. */
  surfaces(job: Job): Readonly<Record<string, string>> {
    const { webOutputKey } = JSON.parse(job.definition) as StackDefinition;
    return { [webOutputKey ?? "Web"]: this.surface(job) };
  }

  /** Every request the gateway relays for this job goes to its own stage address and nowhere else. */
  surfaceTransport(job: Job): (target: URL, init: RequestInit) => Promise<Response> {
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.surfaceTransport(job);
    return async (target, init) => {
      if (this.jobEngine(job) !== this) throw authorityUnavailable();
      const web = this.options.simulatorWeb;
      if (!web || target.pathname !== new URL(this.surface(job)).pathname)
        throw new HostError(404, "Challenge route not exposed.");
      const unit = unitOf(job);
      const { webOutputKey } = JSON.parse(job.definition) as StackDefinition;
      const contentType = new Headers(init.headers).get("content-type");
      return web(stageAddress(unit.outputs?.[webOutputKey ?? ""], unit.region), {
        method: init.method ?? "GET",
        search: target.search,
        ...(contentType ? { contentType } : {}),
        ...(init.body instanceof ArrayBuffer ? { body: init.body } : {}),
      });
    };
  }

  async view(context: Context): Promise<Record<string, unknown>> {
    return {
      problems: await Promise.all(
        context.event.problems.map(async (problem) => {
          const job = context.jobs.find((candidate) => candidate.problemId === problem.problemId);
          return {
            ...this.problemView(context, problem),
            deployLog: job
              ? await this.deploymentLogs(context, job.jobId).catch(() => ({
                  cursor: "",
                  entries: [],
                  // A telemetry failure must not discard retained problem or score data.
                  // Do not disclose AWS errors, which may contain credentials or resource data.
                  error: "unavailable" as const,
                }))
              : { cursor: "", entries: [] },
          };
        }),
      ),
    };
  }

  async deploymentLogs(
    context: Context,
    jobId: string,
    options: DeploymentLogPageOptions = {},
  ): Promise<DeploymentLogPage> {
    const job = context.jobs.find((candidate) => candidate.jobId === jobId);
    if (!job || job.teamId !== context.team.teamId || job.eventId !== context.event.eventId)
      throw new HostError(403, "This environment does not belong to your team.", "unauthorized");
    if (
      !context.event.problems.some(
        (problem) => problem.problemId === job.problemId && problem.definition === job.definition,
      )
    )
      throw new HostError(409, "This environment changed.", "not_ready");
    const engine = this.jobEngine(job);
    if (engine !== this) return engine.deploymentLogs(context, jobId, options);
    const limit = options.limit ?? 100;
    if (!Number.isInteger(limit) || limit < 1 || limit > 100)
      throw new HostError(400, "Limit must be from 1 to 100.", "invalid_limit");
    let cursor: ReturnType<typeof deploymentLogCursor>;
    try {
      cursor = deploymentLogCursor(jobId, options.nextToken);
    } catch {
      throw new HostError(400, "Invalid deployment log cursor.", "invalid_next_token");
    }
    if (!job.unit) return { cursor: "", entries: [] };
    const unit = unitOf(job);
    const target = awsTargetOf(context.team);
    if (
      unit.accountId !== target.accountId ||
      unit.roleArn !== `arn:aws:iam::${target.accountId}:role/${target.roleName}`
    )
      throw new HostError(403, "This environment does not belong to your team.", "unauthorized");
    if (!unit.stackId) return { cursor: "", entries: [] };
    const client = this.client(unit, job);
    // Verify the retained stack identity and ownership tag before requesting events.
    const stack = await this.describe(client, unit, job.jobId);
    if (!stack) return { cursor: "", entries: [] };
    const response = await client.send(
      new DescribeStackEventsCommand({ StackName: unit.stackId, NextToken: cursor.pageToken }),
    );
    const view = deploymentLogView(
      (response.StackEvents ?? []).filter((event) => event.StackId === unit.stackId),
    );
    if (cursor.offset > view.entries.length)
      throw new HostError(400, "Invalid deployment log cursor.", "invalid_next_token");
    return deploymentLogPage(
      jobId,
      view,
      cursor.offset,
      limit,
      cursor.pageToken,
      response.NextToken,
    );
  }

  /**
   * The participant portal's single-flag entry (`ParticipantProblemView`). `HostingService`
   * adds what it sets for every runtime: job ID, status, provider and expiry.
   */
  private problemView(
    context: Context,
    problem: Problem,
  ): Omit<ParticipantProblemView, "jobId" | "status" | "provider" | "expiresAt"> {
    const definition = JSON.parse(problem.definition) as StackDefinition;
    const job = context.jobs.find((candidate) => candidate.problemId === problem.problemId);
    const engine = job ? this.jobEngine(job) : this;
    if (engine !== this) return engine.problemView(context, problem);
    const unit = job?.unit ? unitOf(job) : undefined;
    const events = context.team.scoreEvents.filter(
      (event) => event.problemId === problem.problemId,
    );
    const solved = events.some(isSolve);
    return {
      problemId: problem.problemId,
      name: definition.name,
      ...problemAuthorFields(definition.authors),
      instructions: definition.instructions,
      ...(definition.english ? { i18n: { en: definition.english } } : {}),
      region: unit?.region ?? this.options.region,
      awsAccountId: awsTargetOf(context.team).accountId,
      ...this.simulatorConsoleFields(definition.problemId, unit?.outputs),
      stackOutputs: this.visibleStackOutputs(definition, unit?.outputs),
      score:
        projectScore(
          [
            {
              problemId: problem.problemId,
              ...(definition.scoreFloor !== undefined ? { scoreFloor: definition.scoreFloor } : {}),
            },
          ],
          events,
        ).byProblem[problem.problemId] ?? 0,
      ...(solved ? { lastResult: "ok" as const } : {}),
      scoring:
        definition.scoring.kind === "flag"
          ? {
              kind: "flag",
              points: definition.scoring.points,
              flagSubmitted: solved,
              hints: hintViews(revealedHints(events), definition.scoring.hints),
              ...(definition.scoring.hintReveal
                ? { hintReveal: definition.scoring.hintReveal }
                : {}),
            }
          : { kind: "uptime-flat", pointsPerSuccess: definition.scoring.pointsPerSuccess },
      deployLog: { cursor: "", entries: [] },
    };
  }

  /** The Simulator console kind and the ways in that this problem and Simulator support. */
  private simulatorConsoleFields(problemId: string, outputs: StackUnit["outputs"]) {
    const hasConsole = Boolean(this.options.simulatorConsole);
    return {
      consoleKind: "simulator" as const,
      accessCapabilities: simulatorAccessCapabilities(
        problemId,
        this.options,
        // The Console's own page says whether a server is still starting, so its entry does not
        // wait for endpoint registration or scoring.
        hasConsole &&
          (Boolean(outputs?.ParameterName) ||
            (Boolean(this.options.simulatorInstanceConsole) && Boolean(outputs?.InstanceId))),
      ),
    };
  }

  /**
   * Participant-visible outputs: never the flag, nor addresses that only real AWS answers. The
   * host adds its own link in place of a page's address.
   */
  private visibleStackOutputs(
    definition: StackDefinition,
    outputs: StackUnit["outputs"],
  ): Record<string, string> {
    const flagKey = isFlagStackDefinition(definition) ? definition.flagOutputKey : undefined;
    return Object.fromEntries(
      Object.entries(outputs ?? {}).filter(
        ([key]) =>
          key !== flagKey && key !== definition.webOutputKey && !key.endsWith("ConsoleUrl"),
      ),
    );
  }

  /** Scored against the flag output retained at deploy time; nothing is read from AWS. */
  async submit(context: Context, body: Record<string, unknown>): Promise<EngineResult> {
    const deployed = this.deployed(context, String(body.problemId));
    if (!isFlagStackDefinition(deployed.definition))
      throw new HostError(
        409,
        "This Battle scores through its registered endpoints.",
        "not_flag_problem",
      );
    if (deployed.events.some(isSolve)) return outcome(context, { kind: "already_scored" });
    const outputs = deployed.job.unit ? unitOf(deployed.job).outputs : undefined;
    const expected = outputs?.[deployed.definition.flagOutputKey];
    if (!expected?.trim())
      throw new HostError(
        409,
        "This team's stack has no flag output yet. Ask the organizer to redeploy it.",
        "not_deployed",
      );
    const scoring = deployed.definition.scoring;
    if (flagMatches(String(body.flag), expected)) {
      const event = deployed.record("flag", scoring.points, "ok");
      return outcome(context, { kind: "ok", scoreDelta: event.points }, event);
    }
    const event = deployed.record(
      "flag-wrong",
      scoring.wrongAnswerPenalty ? -scoring.wrongAnswerPenalty : 0,
      "wrong",
    );
    return outcome(
      context,
      {
        kind: "wrong",
        scoreDelta: event.points,
        wrongCount: deployed.events.filter((each) => each.source === "flag-wrong").length + 1,
      },
      event,
    );
  }

  async hint(context: Context, problemId: string, hintId: string): Promise<EngineResult> {
    const deployed = this.deployed(context, problemId);
    if (!isFlagStackDefinition(deployed.definition))
      throw new HostError(404, "This Battle has no hints.", "unknown_hint");
    const hint = deployed.definition.scoring.hints.find((candidate) => candidate.id === hintId);
    if (!hint) throw new HostError(404, "This problem has no such hint.", "unknown_hint");
    const text = { content: hint.content, ...(hint.i18n ? { i18n: hint.i18n } : {}) };
    const revealedAt = revealedHints(deployed.events).get(hint.id);
    if (revealedAt)
      return outcome(context, {
        kind: "already_revealed",
        ...text,
        penaltyApplied: 0,
        revealedAt,
      });
    const event = {
      ...deployed.record("hint", hint.penalty ? -hint.penalty : 0, "ok"),
      hintId: hint.id,
    };
    return outcome(
      context,
      {
        kind: "ok",
        ...text,
        penaltyApplied: hint.penalty,
        revealedAt: event.occurredAt,
      },
      event,
    );
  }

  /** The team's running stack for `problemId`, its score events, and a recorder for new ones. */
  private deployed(context: Context, problemId: string) {
    const problem = context.event.problems.find((candidate) => candidate.problemId === problemId);
    if (!problem) throw new HostError(404, "This event has no such problem.", "unknown_problem");
    const job = context.jobs.find(
      (candidate) => candidate.problemId === problemId && candidate.status === "COMPLETE",
    );
    if (!job) throw new HostError(409, "This team's stack is not deployed.", "not_deployed");
    const occurredAt = new Date(context.now).toISOString();
    return {
      definition: JSON.parse(problem.definition) as StackDefinition,
      job,
      events: context.team.scoreEvents.filter((event) => event.problemId === problemId),
      record: (source: string, points: number, result: ScoreEvent["result"]): ScoreEvent => ({
        jobId: job.jobId,
        problemId,
        source,
        points,
        result,
        occurredAt,
      }),
    };
  }

  private client(unit: StackUnit, job: Job): Pick<CloudFormationClient, "send"> {
    // Saved jobs bypass the current catalog, including cleanup before a deployment retry.
    this.assertSimulatorSupport(job);
    const credentials: CredentialsProvider = async () => {
      if (this.jobEngine(job) !== this) throw authorityUnavailable();
      const assumed = await assumeRoleWithExternalId(
        { sts: this.options.sts },
        {
          roleArn: unit.roleArn,
          jobId: job.jobId,
          externalId: this.options.externalId,
          sessionNamePrefix: "tenkacloud-host-",
        },
      );
      if (this.jobEngine(job) !== this) throw authorityUnavailable();
      return {
        accessKeyId: assumed.AccessKeyId as string,
        secretAccessKey: assumed.SecretAccessKey as string,
        sessionToken: assumed.SessionToken,
        expiration: assumed.Expiration,
      };
    };
    return guardAuthorityClient(this.options.cloudFormation(credentials, unit.region), () => {
      if (this.jobEngine(job) !== this) throw authorityUnavailable();
    });
  }

  private async describe(
    client: Pick<CloudFormationClient, "send">,
    unit: StackUnit,
    jobId: string,
  ): Promise<Stack | undefined> {
    try {
      const out = await client.send(
        new DescribeStacksCommand({ StackName: unit.stackId ?? unit.stackName }),
      );
      const stack = out.Stacks?.[0];
      if (!stack || stack.StackStatus === "DELETE_COMPLETE") return undefined;
      const owned =
        stack.StackName === unit.stackName &&
        stack.Tags?.some((tag) => tag.Key === "tenkacloud:job" && tag.Value === jobId);
      if (!owned) {
        if (!unit.stackId) return undefined;
        throw new Error(`Stack ${unit.stackName} does not belong to job ${jobId}.`);
      }
      if (unit.stackId && stack.StackId !== unit.stackId)
        throw new Error(`Stack ${unit.stackName} changed ID; refusing to use it for job ${jobId}.`);
      return stack;
    } catch (error) {
      if (error instanceof Error && error.message.includes("does not exist")) return undefined;
      throw error;
    }
  }

  private async settle(
    client: Pick<CloudFormationClient, "send">,
    unit: StackUnit,
    jobId: string,
    goal: "CREATE_COMPLETE" | "DELETE_COMPLETE",
  ): Promise<Stack | undefined> {
    const deadline = Date.now() + this.options.timeoutMs;
    for (;;) {
      const stack = await this.describe(client, unit, jobId);
      if (!stack) {
        if (goal === "DELETE_COMPLETE") return undefined;
        throw new Error(`Stack ${unit.stackName} disappeared while it was being created.`);
      }
      if (stack.StackStatus === goal) return stack;
      if (!stack.StackStatus?.endsWith("_IN_PROGRESS"))
        throw new Error(
          `Stack ${unit.stackName} ended ${stack.StackStatus}: ${stack.StackStatusReason ?? "no reason given"}.`,
        );
      if (Date.now() >= deadline)
        throw new Error(`Stack ${unit.stackName} is still ${stack.StackStatus} after the timeout.`);
      await this.options.sleep(this.options.pollIntervalMs);
    }
  }
}

function awsTargetOf(team: Team): AwsTarget {
  if (!team.aws) throw new HostError(422, `Team ${team.internalSlug} has no AWS account.`);
  return team.aws;
}

function revealedHints(events: readonly ScoreEvent[]): ReadonlyMap<string, string> {
  return new Map(
    events.flatMap((event) =>
      event.source === "hint" && event.hintId ? [[event.hintId, event.occurredAt]] : [],
    ),
  );
}

/**
 * The team after one cloud action. Docker's snapshot is not touched, and the totals move by
 * exactly the new event, so points from other runtimes are kept as they are.
 */
function outcome(
  context: Context,
  body: Record<string, unknown>,
  event?: ScoreEvent,
): EngineResult {
  const { team } = context;
  const scoreEvents = event ? [event, ...team.scoreEvents] : team.scoreEvents;
  const score = projectedScore(context.event, scoreEvents).total;
  return {
    status: 200,
    body: { ...body, totalScore: score },
    snapshot: team.snapshot,
    score,
    completedProblems: team.completedProblems + (event && isSolve(event) ? 1 : 0),
    scoreEvents,
  };
}
