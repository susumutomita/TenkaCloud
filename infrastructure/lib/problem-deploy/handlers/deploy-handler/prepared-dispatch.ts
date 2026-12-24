/**
 * [Composite Runtime / Issues #2064, #2747] Reusable dispatch seam for an already-created
 * deployment job.
 *
 * This is the single provider-neutral handoff into `RuntimeDeployInput`. Composite bindings are
 * supplied as `parameters`; single-provider callers omit them and preserve their previous payload.
 */

import { DEFAULT_ENTRY } from "@tenkacloud/problem-runtime";
import {
  optionalParametersField,
  type ProblemRuntimeAdapter,
  type RuntimeDeployInput,
} from "../shared/runtime/adapter.js";

export interface PreparedDeploymentDispatch {
  readonly adapter: Pick<ProblemRuntimeAdapter, "deploy">;
  readonly jobId: string;
  readonly tenantId: string;
  readonly problemId: string;
  readonly problemDir: string;
  readonly catalogKey?: string;
  readonly sourceVersion?: string;
  readonly sourceLocation?: string;
  readonly teamSlug: string;
  readonly namePrefix: string;
  readonly region: string;
  readonly awsAccountId: string;
  readonly competitorRoleArn?: string;
  readonly externalIdParameterName?: string;
  readonly challengePayloadUrl?: string;
  /** Explicit Composite output bindings after all sensitivity and dependency checks. */
  readonly parameters?: Readonly<Record<string, string>>;
  /** A Composite target's own CloudFormation template; absent for the problem's `template.yaml`. */
  readonly templateEntry?: string;
}

/**
 * Each AWS target of a Composite deploys the template that it names. The other providers read
 * `entry` in their adapter, and a problem with a single runtime has its `template.yaml`.
 */
export function compositeTemplateField(row: {
  readonly parentDeploymentId?: string;
  readonly runtimeProvider?: string;
  readonly runtimeEntry?: string;
}): Pick<PreparedDeploymentDispatch, "templateEntry"> {
  const { parentDeploymentId, runtimeProvider, runtimeEntry } = row;
  return parentDeploymentId &&
    runtimeProvider === "aws" &&
    runtimeEntry &&
    runtimeEntry !== DEFAULT_ENTRY
    ? { templateEntry: runtimeEntry }
    : {};
}

export async function dispatchPreparedDeployment(input: PreparedDeploymentDispatch): Promise<void> {
  const deployInput: RuntimeDeployInput = {
    jobId: input.jobId,
    correlationId: input.jobId,
    tenantId: input.tenantId,
    problemId: input.problemId,
    problemDir: input.problemDir,
    ...(input.catalogKey ? { catalogKey: input.catalogKey } : {}),
    ...(input.sourceVersion ? { sourceVersion: input.sourceVersion } : {}),
    ...(input.sourceLocation ? { sourceLocation: input.sourceLocation } : {}),
    teamSlug: input.teamSlug,
    namePrefix: input.namePrefix,
    region: input.region,
    awsAccountId: input.awsAccountId,
    ...(input.competitorRoleArn ? { competitorRoleArn: input.competitorRoleArn } : {}),
    ...(input.externalIdParameterName
      ? { externalIdParameterName: input.externalIdParameterName }
      : {}),
    ...(input.challengePayloadUrl ? { challengePayloadUrl: input.challengePayloadUrl } : {}),
    ...optionalParametersField(input.parameters),
    ...(input.templateEntry ? { templateEntry: input.templateEntry } : {}),
  };
  await input.adapter.deploy(deployInput);
}
