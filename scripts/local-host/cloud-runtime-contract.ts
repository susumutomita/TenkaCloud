import type { ProblemAuthor } from "../../packages/portal-contracts/src/problem-authors";
import type { ProblemEndpointSlot } from "../../packages/problem-sdk/src/endpoints-metadata.js";
import type {
  ProblemDisruptionEntry,
  ProblemPhaseEntry,
} from "../../packages/problem-sdk/src/metadata-parser.js";
import type { UptimeFlatScoringMetadata } from "../../packages/problem-sdk/src/scoring-metadata.js";
import type { ContainerVerifyScoring } from "../lib/problem-presentation";
import { HostError, type Job } from "./model";

/** A problem deployed as one CloudFormation stack in each team's own AWS account. */
export interface StackDefinitionBase {
  readonly source?: import("../problem-pack/catalog-read").Revision;
  readonly authors?: readonly ProblemAuthor[];
  kind: "cloudformation";
  problemId: string;
  templateBody: string;
  cfnParameters: Record<string, string>;
  name: string;
  instructions: string;
  /** English overlay without the author-only description. */
  english?: { name?: string; instructions?: string };
  disruptions?: ProblemDisruptionEntry[];
  phases?: ProblemPhaseEntry[];
  /** The stack output holding the page participants open, relayed by the exercise gateway. */
  webOutputKey?: string;
  /** Explicit per-problem projection policy, pinned when the event is created. */
  scoreFloor?: number;
}

export interface FlagStackDefinition extends StackDefinitionBase {
  /** The stack output holding the flag. Participants never see it through the host. */
  flagOutputKey: string;
  scoring: Omit<ContainerVerifyScoring, "kind"> & { kind: "flag" };
}

export interface UptimeStackDefinition extends StackDefinitionBase {
  endpoints: readonly ProblemEndpointSlot[];
  scoring: UptimeFlatScoringMetadata & { kind: "uptime-flat" };
  hostHintOutputKey: "Ec2HostHint";
}

export type StackDefinition = FlagStackDefinition | UptimeStackDefinition;

/** Recorded before CreateStack, so an interrupted create can still be cleaned up. */
export interface StackUnit {
  kind: "cloudformation";
  /** Pinned before CreateStack; absent only for legacy single-connection/AWS jobs. */
  simulatorAuthority?: import("./simulator-authority").SimulatorAuthority;
  accountId: string;
  roleArn: string;
  region: string;
  stackName: string;
  stackId?: string;
  outputs?: Record<string, string>;
}

export function unitOf(job: Job): StackUnit {
  if (!job.unit) throw new Error(`Job ${job.jobId} owns no stack.`);
  return JSON.parse(job.unit) as StackUnit;
}

/** The refusal for stacks an older revision deployed into a real AWS account. */
export function retiredAwsRuntime(): HostError {
  return new HostError(
    503,
    "This event contains AWS resources from an older hosting revision. They are not operated by local hosting. Keep their state and use the reviewed cloud or legacy cleanup workflow; no AWS resources were changed.",
    "aws_not_configured",
  );
}
