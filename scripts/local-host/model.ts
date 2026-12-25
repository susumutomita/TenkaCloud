import type { EventDivisions, TeamDivision } from "../../packages/portal-contracts/src/divisions";
import {
  type ProblemAuthor,
  problemAuthorFields,
} from "../../packages/portal-contracts/src/problem-authors";
import type { ProgressionGateConfig } from "../../packages/problem-sdk/src/progression-gate.js";
import type { InternetAccessGrant } from "./internet-grant-store";

/** Local hosting's durable records. Private runtime descriptors never enter browser responses. */
type SqlBinding = string | number | null;

export interface SqlStatement {
  finalize?(): void;
  get(...values: SqlBinding[]): unknown;
  all(...values: SqlBinding[]): unknown[];
  run(...values: SqlBinding[]): unknown;
}

export interface SqlDatabase {
  exec(sql: string): void;
  prepare(sql: string): SqlStatement;
  close(): void;
}

export interface Problem {
  problemId: string;
  name: string;
  definition: string;
  runtime?: "docker" | "coordination" | "cloudformation" | "submission" | "application";
  /** Organizer-only catalog text; never copied into a participant response. */
  organizerContent?: OrganizerProblemContent;
  /** Public metadata of a problem that the organizer console's build cannot contain. */
  organizerMetadata?: Readonly<Record<string, unknown>>;
  publicCatalog?: import("../../packages/portal-contracts/src/problem-catalog").ProblemCatalogEntry;
  skillCatalog?: import("../../packages/portal-contracts/src/skill-evidence").SkillCatalogSnapshot;
}

export interface OrganizerProblemContent {
  readonly authors?: readonly ProblemAuthor[];
  readonly i18n?: {
    readonly en?: { readonly description?: string; readonly learningGoals?: readonly string[] };
  };
  readonly description: string;
  readonly learningGoals: readonly string[];
}

function optionalEnglish(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  const english = (value as Record<string, unknown>).en;
  return english && typeof english === "object" && !Array.isArray(english)
    ? (english as Record<string, unknown>)
    : {};
}

/** Optional display text must not add runtime requirements to an existing problem. */
export function organizerProblemContent(metadata: {
  authors?: unknown;
  i18n?: unknown;
  description?: unknown;
  learningGoals?: unknown;
}): OrganizerProblemContent | undefined {
  const learningGoals = metadata.learningGoals ?? [];
  if (
    typeof metadata.description !== "string" ||
    !metadata.description.trim() ||
    !Array.isArray(learningGoals) ||
    !learningGoals.every((goal) => typeof goal === "string")
  )
    return undefined;
  const english = optionalEnglish(metadata.i18n);
  const translated = {
    ...(typeof english.description === "string" && english.description.trim()
      ? { description: english.description }
      : {}),
    ...(Array.isArray(english.learningGoals) &&
    english.learningGoals.every((goal) => typeof goal === "string")
      ? { learningGoals: english.learningGoals as string[] }
      : {}),
  };
  return {
    ...problemAuthorFields(metadata.authors),
    description: metadata.description,
    learningGoals,
    ...(Object.keys(translated).length ? { i18n: { en: translated } } : {}),
  };
}

/** Which runtime owns a pinned problem definition. */
export type DefinitionKind =
  | "compose"
  | "coordination"
  | "cloudformation"
  | "submission"
  | "application";

const NAMED_KINDS: readonly DefinitionKind[] = [
  "coordination",
  "cloudformation",
  "submission",
  "application",
];

export function definitionKind(definition: string): DefinitionKind {
  const { kind } = JSON.parse(definition) as { kind?: unknown };
  if (kind === undefined) return "compose";
  const named = NAMED_KINDS.find((candidate) => candidate === kind);
  if (named) return named;
  throw new Error(`Unknown problem definition kind: ${JSON.stringify(kind)}`);
}

/** Whether a stopped environment keeps its state; without that it can only be removed. */
export function pausable(definition: string): boolean {
  return !["cloudformation", "application"].includes(definitionKind(definition));
}

export interface HostedEvent {
  eventId: string;
  name: string;
  status: "DRAFT" | "DEPLOYING" | "READY" | "ENDED" | "TEARDOWN" | "ARCHIVED";
  createdAt: string;
  updatedAt: string;
  startsAt?: string;
  endsAt?: string;
  expiresAt: number;
  scoringLocked: boolean;
  scoringLockedAt?: string;
  /** Elapsed lock time excluded from the shared Battle clock. */
  coordinationPausedMs?: number;
  scoreboardFreezeMinutes: number;
  problems: Problem[];
  progressionGate?: ProgressionGateConfig;
  containerMode?: "on-demand";
  networkIsolationVersion?: 1;
  /** Omission preserves native host scoring for existing events. Fixed at creation. */
  scoringAuthority?: "ctfd";
  /** Issue #3591: every team of this event belongs to a division. Fixed at creation. */
  divisions?: EventDivisions;
}

export interface ScoreEvent {
  jobId: string;
  problemId: string;
  source: string;
  points: number;
  result: "ok" | "wrong";
  occurredAt: string;
  /** The revealed hint of a `hint` event whose runtime keeps no other record of reveals. */
  hintId?: string;
  assurance?: "server-checked-answer" | "self-reported";
  edition?: string;
}

/** An accepted answer. A problem counts as completed once it has one. */
export function isSolve(event: ScoreEvent): boolean {
  return (event.source === "flag" || event.source === "self-report") && event.result === "ok";
}

export interface Team {
  teamId: string;
  eventId: string;
  internalSlug: string;
  displayName: string;
  loginKey: string;
  snapshot: string | null;
  score: number;
  completedProblems: number;
  scoreEvents: ScoreEvent[];
  /** Where this team's cloud problems are deployed; required when the event has one. */
  aws?: AwsTarget;
  /** Set for every team of an event with divisions, and for no other team. */
  division?: TeamDivision;
  /** The AI agent's own credential in the `pair` and `ai` divisions; stored like `loginKey`. */
  agentKey?: string;
}

/** A competitor account prepared with `competitor-bootstrap.yaml`. */
export interface AwsTarget {
  /** Explicit internal binding; participant requests cannot choose a transport. */
  simulatorAuthority?: import("./simulator-authority").SimulatorAuthority;
  accountId: string;
  roleName: string;
}

/** Registration is host-local; the shared ExternalId stays in its private key file. */
export interface CompetitorAccount {
  /** Distinguishes delete/re-register while verification is awaiting transport. */
  registrationId?: string;
  simulatorAuthority?: import("./simulator-authority").SimulatorAuthority;
  awsAccountId: string;
  region: string;
  competitorRoleName: string;
  alias?: string;
  verified: boolean;
  verifiedAt?: string;
  createdAt: string;
  updatedAt: string;
}

/** Supplied only when the host starts with AWS enabled; tests inject a local verifier. */
export interface AccountConnection {
  /** Explicit external connections; only safe descriptors may reach organizer APIs. */
  readonly authorities?: readonly (import("./simulator-authority").SimulatorAuthority & {
    readonly region: string;
    readonly awsAccountId: string;
    readonly bootstrapRoleName: string;
  })[];
  selectAuthority?(binding: import("./simulator-authority").SimulatorAuthority): AccountConnection;
  readonly simulator?: {
    readonly endpoint: string;
    readonly awsAccountId: string;
    readonly bootstrapRoleName: string;
    readonly region: string;
  };
  readonly region: string;
  readonly operatorAccountId: string;
  readonly externalId: string;
  verify(accountId: string, roleName: string): Promise<void>;
}

export interface Job {
  /** Required before first creation, including deferred jobs after controller restart. */
  networkIsolationVersion?: 1;
  jobId: string;
  eventId: string;
  teamId: string;
  problemId: string;
  definition: string;
  offset: number;
  /** Exact Compose port ownership, retained while stopped. Missing means a legacy offset plan. */
  runtimePorts?: import("./runtime-ports").RuntimePorts;
  /** Active-only gateway slot; releasing it never changes the runtime port map. */
  gatewaySlot?: number;
  /** `STOPPED`: the organizer halted this one environment; containers and data are kept. */
  status: "PENDING" | "IN_PROGRESS" | "COMPLETE" | "FAILED" | "STOPPED" | "DELETING" | "DELETED";
  /** Committed before a runtime can be created; retained until physical cleanup succeeds. */
  unit: string | null;
  error?: string;
  /** Correlates an on-demand failure with organizer deployment details. */
  diagnostic?: {
    reference: string;
    operation: "start" | "stop" | "restart" | "teardown" | "recover";
    problemId: string;
  };
  /** Successful creation time for this deployment generation; resuming preserves it. */
  deployedAt?: number;
  /** An organizer operation on this single environment that has not finished yet. */
  operation?: JobOperation;
  /** A managed local shutdown stopped this runtime; resume in place without recreating it. */
  resumeAfterLocalDown?: boolean;
}

/** One team's uptime scorer state. The generation changes when its stack is redeployed. */
export interface UptimeState {
  revision: number;
  generation?: string;
  readyAt?: number;
  endpointsHealth?: string;
  lastResult?: "ok" | "fail";
  hostHintHealth?: { frontend: boolean; api: boolean; checkedAt: string };
}

export interface UptimeOverride {
  slot: string;
  overrideUrl: string;
  updatedAt: string;
}

export interface UptimeObservation {
  eventId: string;
  teamId: string;
  problemId: string;
  minute: number;
  generation: string;
  checkedAt: string;
  scoreDelta: number;
  endpointsHealth: string;
  hostHintHealth: UptimeState["hostHintHealth"];
  /** Whether both registrations named this team's own server. Absent on older rows. */
  ownServer?: boolean;
}

/** Organizer operations on one team/problem environment. */
export type JobOperation = "stop" | "restart" | "teardown";

export interface Context {
  event: HostedEvent;
  team: Team;
  jobs: Job[];
  now: number;
}

export interface EngineResult {
  status: number;
  body: Record<string, unknown>;
  snapshot: string | null;
  score: number;
  completedProblems: number;
  scoreEvents: ScoreEvent[];
}

export interface RuntimeEngine {
  readonly catalogWarnings?: readonly string[];
  bindVpnIngress?(
    ingress: import("./vpn/native-backend").VpnIngress,
    gatewayPort?: (job: Job) => number,
  ): void;
  internetAccessAvailability?(): { available: boolean; reason?: string };
  checkInternetAccess?(addresses: readonly string[]): void;
  updateInternetAccess?(
    eventId: string,
    problemId: string,
    persist: () => void,
    operation?: "approve" | "revoke",
  ): Promise<void>;
  /** Local adapter seam backed by the existing private host ledger, never a second store. */
  bindNetworkState?(state: {
    internetGrant?(eventId: string, problemId: string): InternetAccessGrant | undefined;
    jobs(): readonly Job[];
    retain(
      updates: readonly {
        jobId: string;
        unit: string;
        status?: "STOPPED" | "FAILED";
        error?: string;
      }[],
    ): void;
  }): void;
  publishedWebTarget?(
    context: Context,
    ownProblemId: string,
    target: { teamId: string; problemId: string; serviceId: string },
  ): Promise<{ job: Job; address: string; port: number }>;
  networkView?(
    context: Context,
    problemId: string,
  ): Promise<import("./network-publication").NetworkPublicationView>;
  networkSupported?(job: Job): boolean;
  drainNetworkChecks?(): Promise<void>;
  closeTransports?(): Promise<void>;
  auditNetworks?(): Promise<void>;
  networkRequirement?(definition: string): 1 | undefined;
  publishNetworkService?(
    context: Context,
    problemId: string,
    serviceId: string,
    published: boolean,
  ): Promise<void>;
  readonly supportsOnDemand?: boolean;
  containerCost?(definition: string): import("./container-budget").ContainerCost;
  disruptionAdapter?(): import("./disruption-model").DisruptionAdapter | undefined;
  /** Whether disruptions must wait for this deployment's initial guest readiness. */
  requiresGuestReadiness?(job: Job): boolean;
  /** A job-specific uptime probe; undefined keeps the public HTTP probe. */
  uptimeProbe?(job: Job): import("../lib/http-probe-client").ProbeFn | undefined;
  readonly hasAws?: boolean;
  participantAwsAccess?(args: {
    kind: import("./participant-aws-contract").ParticipantAwsAccess["kind"];
    job: Job;
    assertCurrent: () => void;
  }): Promise<import("./participant-aws-contract").ParticipantAwsAccess>;
  catalog(): readonly Problem[];
  requiresGateway?(definition: string): boolean;
  coordinationPlugin?(problem: Problem): import("./coordination-core").HostPlugin;
  start(job: Job, retain: (unit: string | null) => void): Promise<void>;
  recover(job: Job): Promise<void>;
  /** Remove the environment's containers and volumes (teardown). */
  stop(job: Job): Promise<void>;
  /** Halt a running environment's containers, keeping them and their data. */
  pause(job: Job): Promise<void>;
  /** Restart a halted or running environment in place and wait until it is reachable. */
  resume(job: Job): Promise<void>;
  /** Organizer-only: how far a start that is still running has come. */
  startProgress?(job: Job): string | undefined;
  /** How many environments of this problem can run at once; undefined when there is no limit. */
  maximumInstances?(definition: string): number | undefined;
  deploymentLogs?(
    context: Context,
    jobId: string,
    options?: import("./deployment-logs").DeploymentLogPageOptions,
  ): Promise<import("./deployment-logs").DeploymentLogPage>;
  view(context: Context): Promise<Record<string, unknown>>;
  submit(context: Context, body: Record<string, unknown>): Promise<EngineResult>;
  /** Read the running exercise's verdict without recording scores or participant progress. */
  evaluate?(job: Job, submission: string): Promise<boolean>;
  hint(context: Context, problemId: string, hintId: string): Promise<EngineResult>;
  surface(job: Job): string;
  surfaces?(job: Job): Readonly<Record<string, string>>;
  gatewayPolicy?(job: Job): { applicationRoutes: boolean; deniedPaths: readonly string[] };
  /** How the gateway reaches this job's surface; undefined keeps the plain loopback request. */
  surfaceTransport?(job: Job): ((target: URL, init: RequestInit) => Promise<Response>) | undefined;
  terminalSupported?(job: Job): boolean;
  openTerminal?(
    job: Job,
    handlers: import("./container/terminal-shell").TerminalHandlers,
    assertCurrent: () => void,
  ): Promise<import("./container/terminal-shell").TerminalProcess>;
  workbench?(
    job: Job,
    action: import("./container/workbench-client").WorkbenchAction,
    body?: unknown,
  ): Promise<unknown>;
  /** Host ports the problem would publish at `offset`, so a slot can be probed before use. */
  hostPorts?(
    definition: string,
    offset: number,
    runtimePorts?: import("./runtime-ports").RuntimePorts,
  ): readonly number[];
}

export class HostError extends Error {
  constructor(
    readonly status: number,
    message: string,
    readonly kind = "request_failed",
  ) {
    super(message);
    this.name = "HostError";
  }
}

export function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new HostError(400, "A JSON object is required.");
  }
  return value as Record<string, unknown>;
}

export function text(value: unknown, label: string, max = 120): string {
  if (
    typeof value !== "string" ||
    !value.trim() ||
    value.length > max ||
    [...value].some((character) => character < " ")
  ) {
    throw new HostError(400, `${label} must be a nonempty string of at most ${max} characters.`);
  }
  return value.trim();
}

export type Gate =
  | { kind: "ok" }
  | {
      kind: "scoring_not_started";
      startsAt?: string;
    }
  | {
      kind: "scoring_ended";
      endsAt?: string;
    }
  | { kind: "scoring_locked" };

/** Scoring is over for good once an event ends, is torn down or is archived. */
export function scoringEnded(event: HostedEvent): boolean {
  return event.status === "ENDED" || event.status === "TEARDOWN" || event.status === "ARCHIVED";
}

/** True once the organizer actually started the event; a never-started event has no play. */
export function hasStarted(event: HostedEvent, now: number): boolean {
  return event.startsAt !== undefined && Date.parse(event.startsAt) <= now;
}

export function gate(event: HostedEvent, now: number): Gate {
  if (scoringEnded(event) || (event.endsAt && Date.parse(event.endsAt) <= now)) {
    return { kind: "scoring_ended", endsAt: event.endsAt };
  }
  if (event.status !== "READY" || !event.startsAt || Date.parse(event.startsAt) > now) {
    return { kind: "scoring_not_started", startsAt: event.startsAt };
  }
  return event.scoringLocked ? { kind: "scoring_locked" } : { kind: "ok" };
}

export function assertPlaying(event: HostedEvent, now: number): void {
  const result = gate(event, now);
  if (result.kind !== "ok") throw new HostError(409, result.kind, result.kind);
}
