import type { FlagStackDefinition, StackUnit } from "../cloud-runtime-contract";
import type { HostedEvent, Job, Problem, Team } from "../model";
import type { HostStore } from "../store";

/**
 * CloudFormation problems as an older hosting revision pinned them on its events and deployed them
 * to real AWS accounts. Local hosting operates no such account; these fixtures model the saved
 * state it still has to read and refuse.
 */
const TEMPLATE = "AWSTemplateFormatVersion: '2010-09-09'\nResources: {}\n";

export const LEGACY_FLAG_STACK: FlagStackDefinition = {
  kind: "cloudformation",
  problemId: "hello-world",
  templateBody: TEMPLATE,
  cfnParameters: {},
  name: "Hello World",
  instructions: "Read the flag from the stack output.",
  disruptions: [],
  phases: [],
  scoreFloor: 0,
  flagOutputKey: "Flag",
  scoring: {
    kind: "flag",
    points: 100,
    wrongAnswerPenalty: 10,
    hints: [{ id: "hint-1", content: "Open the stack outputs.", penalty: 30 }],
  },
};

export function legacyStackProblem(definition: FlagStackDefinition): Problem {
  return {
    problemId: definition.problemId,
    name: definition.name,
    definition: JSON.stringify(definition),
    runtime: "cloudformation",
  };
}

function legacyStackUnit(outputs: Record<string, string> = {}): StackUnit {
  return {
    kind: "cloudformation",
    accountId: "111111111111",
    roleArn: "arn:aws:iam::111111111111:role/TenkaCloud-CompetitorDeploy-Role",
    region: "ap-northeast-1",
    stackName: "tc-legacy-stack",
    stackId: "arn:aws:cloudformation:ap-northeast-1:111111111111:stack/tc-legacy-stack/legacy",
    outputs,
  };
}

/** Write a started legacy event with one team and a running stack job per problem. */
export function seedLegacyAwsEvent(
  store: HostStore,
  options: {
    eventId: string;
    teamId: string;
    now: number;
    problems: readonly Problem[];
    outputs?: Record<string, string>;
  },
): { event: HostedEvent; team: Team; jobs: Job[] } {
  const at = new Date(options.now).toISOString();
  const event: HostedEvent = {
    eventId: options.eventId,
    name: "Event from an older hosting revision",
    status: "READY",
    createdAt: at,
    updatedAt: at,
    startsAt: at,
    expiresAt: Math.floor(options.now / 1000) + 365 * 24 * 3600,
    scoringLocked: false,
    scoreboardFreezeMinutes: 0,
    problems: [...options.problems],
  };
  const team: Team = {
    teamId: options.teamId,
    eventId: options.eventId,
    internalSlug: "alpha",
    displayName: "alpha",
    loginKey: `legacy-team-login-key-${options.teamId}`,
    snapshot: null,
    score: 0,
    completedProblems: 0,
    scoreEvents: [],
    aws: { accountId: "111111111111", roleName: "TenkaCloud-CompetitorDeploy-Role" },
  };
  const jobs: Job[] = options.problems.map((problem, index) => ({
    jobId: `${options.eventId.slice(0, 24)}${String(index).padStart(2, "0")}`,
    eventId: options.eventId,
    teamId: options.teamId,
    problemId: problem.problemId,
    definition: problem.definition,
    offset: 0,
    status: "COMPLETE",
    unit: JSON.stringify(legacyStackUnit(options.outputs)),
    deployedAt: options.now,
  }));
  store.transaction(() => {
    store.putEvent(event);
    store.putTeam(team);
    for (const job of jobs) store.putJob(job);
  });
  return { event, team, jobs };
}
