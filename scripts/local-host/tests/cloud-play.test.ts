import { Database } from "bun:sqlite";
import { afterEach, expect, spyOn, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { SkillEvidenceInput } from "../../../apps/application-admin-console/src/lib/skill-evidence";
import { buildSkillEvidence } from "../../../apps/application-admin-console/src/lib/skill-evidence";
import { apiRequest, HOST_KEY, loginAdmin } from "../bench/state-setup";
import { CloudFormationEngine, cloudFormationCatalog } from "../cloudformation-engine";
import { DockerHostingEngine } from "../docker-engine";
import type { Context, ScoreEvent } from "../model";
import { HostingService } from "../service";
import { SIMULATOR_ACCOUNT } from "../simulator-bootstrap";
import { HostStore } from "../store";
import { FakeAws, fakeFlag, fakeParameter, noSsm, SIMULATOR_ENDPOINT } from "./fake-aws";
import { HistoricalCompetitionEngine as CompetitionEngine } from "./historical-competition-fixture";
import { asTeam } from "./participant-session";
import { dockerProblemIds } from "./problem-tree";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const START = Date.parse("2026-09-30T00:00:00.000Z");
const directories: string[] = [];
const stores: HostStore[] = [];
afterEach(() => {
  for (const store of stores.splice(0)) store.close();
  for (const directory of directories.splice(0))
    rmSync(directory, { recursive: true, force: true });
});

const helloWorld = JSON.parse(
  readFileSync(join(root, "problems/challenges/hello-world/metadata.json"), "utf8"),
) as {
  name: string;
  instructions: string;
  scoring: { flagOutputKey: string; hints: { id: string; content: string }[] };
  i18n: { en: { name: string; instructions: string; hints: { id: string; content: string }[] } };
};

interface Created {
  eventId: string;
  teams: { teamId: string; internalSlug: string; teamLoginKey: string }[];
}

function required<T>(value: T | undefined): T {
  if (value === undefined) throw new Error("Expected a value.");
  return value;
}

async function host(
  withAws = true,
  authors?: readonly import("../../../packages/portal-contracts/src/problem-authors").ProblemAuthor[],
) {
  const data = mkdtempSync(join(tmpdir(), "tenka-cloud-play-"));
  directories.push(data);
  const store = new HostStore(new Database(join(data, "host.sqlite")));
  stores.push(store);
  const aws = new FakeAws();
  let clock = START;
  const cloud = new CloudFormationEngine(root, {
    simulatorEndpoint: SIMULATOR_ENDPOINT,
    ssm: noSsm,
    region: "ap-northeast-1",
    externalId: "host-external-id-0123456789",
    operatorAccountId: async () => "999999999999",
    sts: aws.sts as never,
    cloudFormation: aws.cloudFormation as never,
    team: (job) => store.team(job.teamId),
    sleep: async () => undefined,
    pollIntervalMs: 0,
    timeoutMs: 60_000,
  });
  const engine = new CompetitionEngine(root, data, true, withAws ? cloud : undefined);
  if (authors) {
    for (const problem of engine.catalog()) {
      const definition = JSON.parse(problem.definition);
      if (definition.kind === "cloudformation") definition.authors = authors;
      if (definition.kind === "coordination") definition.metadata.authors = authors;
      problem.definition = JSON.stringify(definition);
    }
  }
  const service = new HostingService(store, engine, HOST_KEY, () => clock);
  if (withAws)
    service.accountConnection = {
      region: "ap-northeast-1",
      operatorAccountId: "999999999999",
      externalId: "host-external-id-0123456789",
      verify: async (accountId, roleName) => {
        await aws.sts.send(
          new (await import("@aws-sdk/client-sts")).AssumeRoleCommand({
            RoleArn: `arn:aws:iam::${accountId}:role/${roleName}`,
            ExternalId: "host-external-id-0123456789",
            RoleSessionName: "test-verify",
          }),
        );
      },
    };
  const token = await loginAdmin(service);
  if (withAws) {
    await service.admin(
      apiRequest({
        method: "POST",
        path: "/admin/competitor-accounts",
        token,
        body: { awsAccountId: SIMULATOR_ACCOUNT },
      }),
    );
    await service.admin(
      apiRequest({
        method: "POST",
        path: `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}/verify`,
        token,
      }),
    );
  }
  return {
    store,
    aws,
    service,
    engine,
    adminToken: token,
    advance: (milliseconds: number) => {
      clock += milliseconds;
    },
    admin: (method: string, path: string, body: Record<string, unknown> = {}) =>
      service.admin(apiRequest({ method, path, token, body })),
    as: (team: Created["teams"][number]) => ({
      get: async (path: string) =>
        (await asTeam(service, apiRequest({ method: "GET", path, token: team.teamLoginKey })))
          .body as Record<string, unknown>,
      post: (path: string, body: Record<string, unknown> = {}) =>
        asTeam(service, apiRequest({ method: "POST", path, token: team.teamLoginKey, body })),
    }),
  };
}

type Host = Awaited<ReturnType<typeof host>>;

function stackName(fixture: Host, teamSlug: string): string {
  const name = fixture.aws.created.find((input) =>
    String(input.StackName).startsWith(`tc-hello-world-${teamSlug}-`),
  )?.StackName;
  if (!name) throw new Error(`Expected a stack for ${teamSlug}.`);
  return name;
}

/** Battle plus hello-world for two teams in the Simulator's one account, deployed and started. */
async function startedEvent(fixture: Host): Promise<Created> {
  const created = await fixture.admin("POST", "/events", {
    name: "cloud and battle",
    teams: [
      { internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT },
      { internalSlug: "beta", awsAccountId: SIMULATOR_ACCOUNT },
    ],
    problems: [{ problemId: "crypto-battle" }, { problemId: "hello-world" }],
  });
  expect(created.status).toBe(201);
  const event = created.body as Created;
  expect((await fixture.admin("POST", `/events/${event.eventId}/deploy`)).status).toBe(202);
  await fixture.service.drain();
  expect(fixture.store.event(event.eventId).status).toBe("READY");
  await fixture.admin("PATCH", `/events/${event.eventId}/schedule`, { startNow: true });
  return event;
}

function teams(event: Created) {
  return { alpha: required(event.teams[0]), beta: required(event.teams[1]) };
}

function submit(fixture: Host, team: Created["teams"][number], flag: string) {
  return fixture.as(team).post("/portal/me/submit-flag", { problemId: "hello-world", flag });
}

function problem(me: Record<string, unknown>, problemId: string): Record<string, unknown> {
  return required(
    (me.problems as Record<string, unknown>[]).find((each) => each.problemId === problemId),
  );
}

test("a mixed Battle and hello-world event deploys every team and shows the stack without its flag", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);

  const jobs = fixture.store.jobs(event.eventId);
  expect(jobs.map((job) => `${job.problemId}:${job.status}`).sort()).toEqual([
    "crypto-battle:COMPLETE",
    "crypto-battle:COMPLETE",
    "hello-world:COMPLETE",
    "hello-world:COMPLETE",
  ]);
  expect(fixture.aws.created.map((input) => input.StackName).sort()).toEqual(
    [stackName(fixture, "alpha"), stackName(fixture, "beta")].sort(),
  );

  const me = await fixture.as(alpha).get("/portal/me");
  expect((me.problems as { problemId: string }[]).map((each) => each.problemId)).toEqual([
    "crypto-battle",
    "hello-world",
  ]);
  const job = required(
    jobs.find((each) => each.teamId === alpha.teamId && each.problemId === "hello-world"),
  );
  const [hint1, hint2] = helloWorld.scoring.hints;
  expect(problem(me, "hello-world")).toEqual({
    jobId: job.jobId,
    problemId: "hello-world",
    name: helloWorld.name,
    instructions: helloWorld.instructions,
    i18n: { en: { name: helloWorld.i18n.en.name, instructions: helloWorld.i18n.en.instructions } },
    region: "ap-northeast-1",
    awsAccountId: SIMULATOR_ACCOUNT,
    consoleKind: "simulator",
    accessCapabilities: ["cli-credentials"],
    provider: "aws",
    status: "COMPLETE",
    stackOutputs: { ParameterName: fakeParameter(stackName(fixture, "alpha")) },
    score: 0,
    scoring: {
      kind: "flag",
      points: 100,
      flagSubmitted: false,
      hints: [
        { id: required(hint1).id, penalty: 20, revealed: false },
        { id: required(hint2).id, penalty: 30, revealed: false },
      ],
    },
    deployLog: {
      cursor: expect.stringMatching(/^[a-f0-9]{64}$/u),
      entries: [
        {
          id: expect.stringMatching(/^[a-f0-9]{64}$/u),
          timestamp: "2026-01-01T00:00:00.000Z",
          source: "deployment",
          level: "success",
          message: `${stackName(fixture, "alpha")} (AWS::CloudFormation::Stack): CREATE_COMPLETE`,
        },
      ],
    },
    eventStartsAt: new Date(START).toISOString(),
    expiresAt: fixture.store.event(event.eventId).expiresAt,
  });
  expect(JSON.stringify(me)).not.toContain(fakeFlag(stackName(fixture, "alpha")));
});

test("stack outputs stay hidden until the event starts", async () => {
  const fixture = await host();
  const created = await fixture.admin("POST", "/events", {
    name: "not started",
    teams: [{ internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT }],
    problems: [{ problemId: "hello-world" }],
  });
  const event = created.body as Created;
  await fixture.admin("POST", `/events/${event.eventId}/deploy`);
  await fixture.service.drain();

  const me = await fixture.as(required(event.teams[0])).get("/portal/me");
  expect(problem(me, "hello-world").stackOutputs).toEqual({});
});

test("a correct flag scores once, trimmed, and a second one is already solved", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);
  const awsCalls = fixture.aws.assumed.length;

  const first = await submit(fixture, alpha, `  ${fakeFlag(stackName(fixture, "alpha"))}\n`);
  expect(first).toEqual({ status: 200, body: { kind: "ok", scoreDelta: 100, totalScore: 100 } });
  const again = await submit(fixture, alpha, fakeFlag(stackName(fixture, "alpha")));
  expect(again).toEqual({ status: 200, body: { kind: "already_scored", totalScore: 100 } });
  // Grading uses the retained flag; only the subsequent views read native deployment logs.
  expect(fixture.aws.assumed).toHaveLength(awsCalls);

  const team = fixture.store.team(alpha.teamId);
  expect(team.score).toBe(100);
  expect(team.completedProblems).toBe(1);
  expect(
    team.scoreEvents.map(({ source, points, result }) => ({ source, points, result })),
  ).toEqual([{ source: "flag", points: 100, result: "ok" }]);
  const me = await fixture.as(alpha).get("/portal/me");
  expect(problem(me, "hello-world")).toMatchObject({
    score: 100,
    lastResult: "ok",
    lastScoredAt: new Date(START).toISOString(),
    scoring: { flagSubmitted: true },
  });
  const detail = await fixture.as(alpha).get("/portal/me/problems/hello-world");
  expect(problem(detail, "hello-world")).toMatchObject({
    lastScoredAt: new Date(START).toISOString(),
    score: 100,
  });
  const board = await fixture.as(alpha).get("/portal/leaderboard");
  expect(
    (board.entries as Record<string, unknown>[]).map(({ teamName, score, completedProblems }) => ({
      teamName,
      score,
      completedProblems,
    })),
  ).toEqual([
    { teamName: "alpha", score: 100, completedProblems: 1 },
    { teamName: "beta", score: 0, completedProblems: 0 },
  ]);
  // Each of the two views reads ownership and events for this team's stack only.
  expect(fixture.aws.assumed).toHaveLength(awsCalls + 4);
  expect(new Set(fixture.aws.assumed.slice(awsCalls).map((call) => call.RoleArn))).toEqual(
    new Set([`arn:aws:iam::${SIMULATOR_ACCOUNT}:role/TenkaCloud-CompetitorDeploy-Role`]),
  );
});

test("a wrong flag, including another team's, costs the wrong-answer penalty", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);

  expect(await submit(fixture, alpha, "TC{guess}")).toEqual({
    status: 200,
    body: { kind: "wrong", scoreDelta: -5, totalScore: 0, wrongCount: 1 },
  });
  expect(await submit(fixture, alpha, fakeFlag(stackName(fixture, "beta")))).toEqual({
    status: 200,
    body: { kind: "wrong", scoreDelta: -5, totalScore: 0, wrongCount: 2 },
  });
  const team = fixture.store.team(alpha.teamId);
  expect(team.score).toBe(0);
  expect(team.completedProblems).toBe(0);
  expect(
    team.scoreEvents.map(({ source, points, result }) => ({ source, points, result })),
  ).toEqual([
    { source: "flag-wrong", points: -5, result: "wrong" },
    { source: "flag-wrong", points: -5, result: "wrong" },
  ]);
  const me = await fixture.as(alpha).get("/portal/me");
  expect(problem(me, "hello-world").lastScoredAt).toBeUndefined();
});

test("pinned hello-world debt, signed Battle loss, and host read models agree", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha, beta } = teams(event);
  expect((await submit(fixture, alpha, "TC{guess}")).body).toMatchObject({
    scoreDelta: -5,
    totalScore: 0,
  });
  expect((await submit(fixture, alpha, fakeFlag(stackName(fixture, "alpha")))).body).toMatchObject({
    scoreDelta: 100,
    totalScore: 95,
  });
  const beforeBattle = fixture.store.team(alpha.teamId);
  expect(beforeBattle.score).toBe(95);
  fixture.advance(1000);
  const battle = {
    jobId: required(fixture.store.jobId(event.eventId, alpha.teamId, "crypto-battle")),
    problemId: "crypto-battle",
    source: "coordination",
    points: -100,
    result: "wrong" as const,
    occurredAt: new Date(START + 1000).toISOString(),
  };
  fixture.store.putTeam({
    ...beforeBattle,
    score: -5,
    scoreEvents: [battle, ...beforeBattle.scoreEvents],
  });
  const me = await fixture.as(alpha).get("/portal/me");
  expect(problem(me, "hello-world").score).toBe(95);
  expect(problem(me, "crypto-battle")).toMatchObject({
    score: -100,
    lastScoredAt: new Date(START + 1000).toISOString(),
  });
  expect(problem(me, "hello-world").lastScoredAt).toBe(new Date(START).toISOString());
  const board = await fixture.as(beta).get("/portal/leaderboard");
  expect(
    (board.entries as { teamId: string; score: number }[]).find(
      (row) => row.teamId === alpha.teamId,
    )?.score,
  ).toBe(-5);
  const detail = await fixture.service.admin(
    apiRequest({
      method: "GET",
      path: `/events/${event.eventId}`,
      token: fixture.adminToken,
      query: new URLSearchParams({ withScoreEvents: "true" }),
    }),
  );
  const history = (
    detail.body as {
      scoreEventsByTeam: {
        teamId: string;
        projectedTotal: number;
        projectedByProblem: Record<string, number>;
        events: { points: number; projectedTotal: number }[];
      }[];
    }
  ).scoreEventsByTeam.find((row) => row.teamId === alpha.teamId);
  expect(history?.projectedTotal).toBe(-5);
  expect(history?.projectedByProblem).toEqual({ "crypto-battle": -100, "hello-world": 95 });
  expect(history?.events.map((entry) => [entry.points, entry.projectedTotal])).toEqual([
    [-5, 0],
    [100, 95],
    [-100, -5],
  ]);
});

test("a submission is refused until the team's stack is running with its flag output", async () => {
  const fixture = await host();
  fixture.aws.flagOutput = "missing";
  const created = await fixture.admin("POST", "/events", {
    name: "missing flag",
    teams: [{ internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT }],
    problems: [{ problemId: "hello-world" }],
  });
  const event = created.body as Created;
  await fixture.admin("POST", `/events/${event.eventId}/deploy`);
  await fixture.service.drain();
  const alpha = required(event.teams[0]);
  const job = required(fixture.store.jobs(event.eventId)[0]);
  expect(fixture.store.event(event.eventId).status).toBe("DEPLOYING");
  expect(job.status).toBe("FAILED");
  expect(job.error).toContain("has no ParameterValue flag output");
  await expect(
    fixture.admin("PATCH", `/events/${event.eventId}/schedule`, { startNow: true }),
  ).rejects.toMatchObject({ status: 409 });
  await expect(submit(fixture, alpha, "TC{}")).rejects.toMatchObject({ status: 409 });

  const unstarted: Context = {
    event: fixture.store.event(event.eventId),
    team: fixture.store.team(alpha.teamId),
    jobs: [job],
    now: START,
  };
  await expect(
    fixture.engine.submit(unstarted, { problemId: "hello-world", flag: "TC{}" }),
  ).rejects.toMatchObject({ status: 409, kind: "not_deployed" });
  expect(fixture.store.team(alpha.teamId).score).toBe(0);
  expect(fixture.store.team(alpha.teamId).scoreEvents).toEqual([]);
});

test("a blank flag output is refused rather than matched by an empty answer", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);
  const job = required(
    fixture.store
      .jobs(event.eventId)
      .find((entry) => entry.teamId === alpha.teamId && entry.problemId === "hello-world"),
  );
  const unit = JSON.parse(required(job.unit ?? undefined));
  unit.outputs.ParameterValue = " ";
  fixture.store.putJob({ ...job, unit: JSON.stringify(unit) });

  await expect(submit(fixture, alpha, "")).rejects.toMatchObject({
    status: 409,
    kind: "not_deployed",
  });
  expect(fixture.store.team(alpha.teamId).scoreEvents).toEqual([]);
});

test("a stack that finished while the host was down is retried, not reported running", async () => {
  const fixture = await host();
  const created = await fixture.admin("POST", "/events", {
    name: "interrupted",
    teams: [{ internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT }],
    problems: [{ problemId: "hello-world" }],
  });
  const event = created.body as Created;
  await fixture.admin("POST", `/events/${event.eventId}/deploy`);
  await fixture.service.drain();
  const job = required(fixture.store.jobs(event.eventId)[0]);
  const unrecorded = JSON.parse(required(job.unit ?? undefined)) as Record<string, unknown>;
  delete unrecorded.outputs;
  fixture.store.putJob({ ...job, status: "IN_PROGRESS", unit: JSON.stringify(unrecorded) });

  await new HostingService(fixture.store, fixture.engine, HOST_KEY, () => START).recover();
  const failed = fixture.store.job(job.jobId);
  expect(failed.status).toBe("FAILED");
  expect(failed.error).toBe(
    `Stack ${stackName(fixture, "alpha")} has no retained ParameterValue flag output.`,
  );

  await fixture.admin("POST", `/events/${event.eventId}/deploy`, { retryFailedOnly: true });
  await fixture.service.drain();
  expect(fixture.store.job(job.jobId).status).toBe("COMPLETE");
  expect(fixture.aws.deleted).toEqual([required(fixture.aws.stacks[0]).stackId]);
  expect(JSON.parse(required(fixture.store.job(job.jobId).unit ?? undefined))).toMatchObject({
    outputs: { ParameterValue: fakeFlag(stackName(fixture, "alpha")) },
  });
});

test("a hint is charged once and only its own content is revealed", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);
  const [hint1, hint2] = helloWorld.scoring.hints;
  const english = helloWorld.i18n.en.hints.find((each) => each.id === required(hint1).id);
  const reveal = () =>
    fixture.as(alpha).post("/portal/me/problems/hello-world/hints/hint-1/reveal");
  const awsCalls = fixture.aws.assumed.length;

  const first = await reveal();
  const revealedAt = new Date(START).toISOString();
  expect(first).toEqual({
    status: 200,
    body: {
      kind: "ok",
      content: required(hint1).content,
      i18n: { en: { content: required(english).content } },
      penaltyApplied: 20,
      totalScore: 0,
      revealedAt,
    },
  });
  fixture.advance(1000);
  expect((await reveal()).body).toEqual({
    kind: "already_revealed",
    content: required(hint1).content,
    i18n: { en: { content: required(english).content } },
    penaltyApplied: 0,
    totalScore: 0,
    revealedAt,
  });
  await expect(
    fixture.as(alpha).post("/portal/me/problems/hello-world/hints/hint-9/reveal"),
  ).rejects.toMatchObject({ status: 404, kind: "unknown_hint" });

  const team = fixture.store.team(alpha.teamId);
  expect(team.score).toBe(0);
  expect(
    team.scoreEvents.map(({ source, points, hintId }) => ({ source, points, hintId })),
  ).toEqual([{ source: "hint", points: -20, hintId: "hint-1" }]);
  // Hint scoring is local; the following participant view fetches deployment logs.
  expect(fixture.aws.assumed).toHaveLength(awsCalls);
  const me = await fixture.as(alpha).get("/portal/me");
  expect((problem(me, "hello-world").scoring as { hints: unknown }).hints).toEqual([
    {
      id: "hint-1",
      penalty: 20,
      revealed: true,
      content: required(hint1).content,
      revealedAt,
      i18n: { en: { content: required(english).content } },
    },
    { id: required(hint2).id, penalty: 30, revealed: false },
  ]);
  expect(problem(me, "hello-world").lastScoredAt).toBeUndefined();
  expect(fixture.aws.assumed).toHaveLength(awsCalls + 2);
});

test("a Battle score, a cloud flag and a cloud hint add up to one total", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha, beta } = teams(event);
  for (const team of [alpha, beta])
    await fixture.as(team).post("/portal/me/coordination/op", { op: { kind: "ready" } });
  fixture.advance(1);
  const projection = (await fixture.as(alpha).get("/portal/me/coordination/projection"))
    .projection as { myContracts: { id: string; allowedMethods: string[] }[] };
  const contract = required(
    projection.myContracts.find((each) => each.allowedMethods.includes("leak")),
  );
  const battle = await fixture
    .as(alpha)
    .post("/portal/me/coordination/op", { op: { kind: "leak", contractId: contract.id } });
  expect(battle.status).toBe(200);
  const battlePoints = fixture.store.team(alpha.teamId).score;
  expect(battlePoints).toBeGreaterThan(0);

  fixture.advance(1000);
  expect((await submit(fixture, alpha, fakeFlag(stackName(fixture, "alpha")))).body).toEqual({
    kind: "ok",
    scoreDelta: 100,
    totalScore: battlePoints + 100,
  });
  fixture.advance(1000);
  await fixture.as(alpha).post("/portal/me/problems/hello-world/hints/hint-2/reveal");

  const team = fixture.store.team(alpha.teamId);
  expect(team.score).toBe(battlePoints + 70);
  expect(team.scoreEvents.reduce((sum, each) => sum + each.points, 0)).toBe(team.score);
  expect(team.scoreEvents.map((each) => each.source)).toEqual(["hint", "flag", "coordination"]);
  const me = await fixture.as(alpha).get("/portal/me");
  expect(problem(me, "crypto-battle").score).toBe(battlePoints);
  expect(problem(me, "hello-world").score).toBe(70);
  const board = await fixture.as(beta).get("/portal/leaderboard");
  expect((board.entries as Record<string, unknown>[])[0]).toMatchObject({
    teamId: alpha.teamId,
    score: battlePoints + 70,
    completedProblems: 1,
  });
});

test("a Docker answer keeps the team's Battle and cloud points and cloud solves", async () => {
  const data = mkdtempSync(join(tmpdir(), "tenka-cloud-combined-"));
  directories.push(data);
  const engine = new CompetitionEngine(root, data);
  const at = (second: number) => new Date(START + second * 1000).toISOString();
  const event = (problemId: string, source: string, points: number, second: number) =>
    ({
      jobId: `${problemId}-job`,
      problemId,
      source,
      points,
      result: points < 0 && source !== "hint" ? "wrong" : "ok",
      occurredAt: at(second),
    }) satisfies ScoreEvent;
  const earlier = [
    event("hello-world", "hint", -20, 3),
    event("hello-world", "flag", 100, 2),
    event("crypto-battle", "coordination", 30, 1),
  ];
  const problems = [...engine.catalog(), ...cloudFormationCatalog(root)].filter((problem) =>
    ["sqli-demo", "crypto-battle", "hello-world"].includes(problem.problemId),
  );
  const context: Context = {
    now: START + 10_000,
    event: {
      eventId: "e",
      name: "mixed",
      status: "READY",
      createdAt: at(0),
      updatedAt: at(0),
      startsAt: at(0),
      expiresAt: 0,
      scoringLocked: false,
      scoreboardFreezeMinutes: 0,
      problems,
    },
    team: {
      teamId: "a",
      eventId: "e",
      internalSlug: "a",
      displayName: "Alpha",
      loginKey: "test-only",
      snapshot: null,
      score: 110,
      completedProblems: 1,
      scoreEvents: earlier,
    },
    jobs: problems.map((each) => ({
      jobId: `${each.problemId}-job`,
      eventId: "e",
      teamId: "a",
      problemId: each.problemId,
      definition: each.definition,
      offset: 0,
      status: "COMPLETE",
      unit: null,
    })),
  };
  const sqlSolve = event("sqli-demo", "flag", 100, 4);
  const docker = spyOn(DockerHostingEngine.prototype, "submit").mockImplementation(
    async (input) => {
      expect(input.event.problems.map((each) => each.problemId)).toEqual(["sqli-demo"]);
      return {
        status: 200,
        body: {},
        snapshot: "SQL snapshot",
        score: 100,
        completedProblems: 1,
        scoreEvents: [sqlSolve],
      };
    },
  );
  try {
    const answer = await engine.submit(context, { problemId: "sqli-demo", flag: "test-only" });
    expect(answer.score).toBe(210);
    expect(answer.completedProblems).toBe(2);
    expect(answer.scoreEvents).toEqual([sqlSolve, ...earlier]);
  } finally {
    docker.mockRestore();
  }
});

test("local hosting offers no AWS problem and preserves an old stack with a clear refusal", async () => {
  const fixture = await host();
  const created = await fixture.admin("POST", "/events", {
    name: "cloud then local",
    teams: [{ internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT }],
    problems: [{ problemId: "hello-world" }],
  });
  const event = created.body as Created;
  await fixture.admin("POST", `/events/${event.eventId}/deploy`);
  await fixture.service.drain();

  const data = mkdtempSync(join(tmpdir(), "tenka-no-aws-"));
  directories.push(data);
  const withoutAws = new CompetitionEngine(root, data);
  expect(
    withoutAws
      .catalog()
      .filter((each) => each.runtime === "docker")
      .map((each) => each.problemId)
      .sort(),
  ).toEqual(dockerProblemIds(root).sort());
  expect(
    withoutAws
      .catalog()
      .filter((each) => each.runtime === "coordination")
      .map((each) => each.problemId),
  ).toEqual(["crypto-battle", "forensic-casebook"]);
  expect(withoutAws.catalog().filter((each) => each.runtime === "cloudformation")).toEqual([]);
  await new HostingService(fixture.store, withoutAws, HOST_KEY, () => START).recover();
  const [job] = fixture.store.jobs(event.eventId);
  expect(job?.status).toBe("FAILED");
  expect(job?.error).toBe(
    "This event contains AWS resources from an older hosting revision. They are not operated by local hosting. Keep their state and use the reviewed cloud or legacy cleanup workflow; no AWS resources were changed.",
  );
  expect(withoutAws.requiresGateway(required(job).definition)).toBe(false);

  await new HostingService(fixture.store, fixture.engine, HOST_KEY, () => START).recover();
  expect(fixture.store.jobs(event.eventId)[0]?.status).toBe("COMPLETE");
});

test("cloud and coordination credits survive event pinning without revealing answers", async () => {
  const authors = [
    { name: "問題作者", profileUrl: "https://example.com/profile" },
    { name: "共同作者" },
  ];
  const fixture = await host(true, authors);
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);
  const me = await fixture.as(alpha).get("/portal/me");
  expect(problem(me, "hello-world").authors).toEqual(authors);
  expect(problem(me, "crypto-battle").authors).toEqual(authors);
  const cloudView = problem(me, "hello-world");
  expect(cloudView).not.toHaveProperty("description");
  expect(cloudView).not.toHaveProperty("flagOutputKey");
  expect(cloudView.stackOutputs).not.toHaveProperty(helloWorld.scoring.flagOutputKey);
  const pinned = fixture.store.event(event.eventId);
  const definition = JSON.parse(
    required(pinned.problems.find((item) => item.problemId === "hello-world")).definition,
  );
  expect(definition.authors).toEqual(authors);
});

test("event report carries pinned Challenge evidence without runtime secrets or participant flags", async () => {
  const fixture = await host();
  const event = await startedEvent(fixture);
  const { alpha } = teams(event);
  await submit(fixture, alpha, fakeFlag(stackName(fixture, "alpha")));
  const pinned = fixture.store
    .event(event.eventId)
    .problems.find((problem) => problem.problemId === "hello-world")?.skillCatalog;
  expect(pinned?.declarations[0]?.skillId).toBe("aws.parameter.read");
  const response = await fixture.service.admin(
    apiRequest({
      method: "GET",
      path: `/events/${event.eventId}`,
      token: fixture.adminToken,
      query: new URLSearchParams({ withScoreEvents: "true" }),
    }),
  );
  const detail = response.body as SkillEvidenceInput;
  expect(
    detail.problems.find((problem) => problem.problemId === "hello-world")?.skillCatalog,
  ).toEqual(pinned);
  expect(
    buildSkillEvidence(detail).find(
      (row) => row.teamId === alpha.teamId && row.problemId === "hello-world",
    )?.status,
  ).toBe("demonstrated");
  const exported = JSON.stringify(detail);
  for (const secret of [
    fakeFlag(stackName(fixture, "alpha")),
    alpha.teamLoginKey,
    "flagOutputKey",
    "hintId",
    "templateBody",
  ])
    expect(exported).not.toContain(secret);
});
