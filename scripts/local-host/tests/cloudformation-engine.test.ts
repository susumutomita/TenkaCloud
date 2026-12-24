import { Database } from "bun:sqlite";
import { afterEach, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  DescribeStackEventsCommand,
  DescribeStacksCommand,
  type StackEvent,
} from "@aws-sdk/client-cloudformation";
import type { ParticipantProblemView } from "@tenkacloud/portal-contracts";
import { apiRequest, HOST_KEY, loginAdmin } from "../bench/state-setup";
import { CloudFormationEngine } from "../cloudformation-engine";
import { startHttpHost } from "../http";
import { type ApiResponse, HostingService } from "../service";
import { SIMULATOR_ACCOUNT } from "../simulator-bootstrap";
import { HostStore } from "../store";
import {
  legacyAuditSnapshot,
  rejectLegacyAuditWrites,
  seedLegacyAudit,
} from "./audit-retirement-fixture";
import { FakeAws, fakeParameter, noSsm, OPERATOR_ACCOUNT, SIMULATOR_ENDPOINT } from "./fake-aws";
import { asTeam } from "./participant-session";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const EXTERNAL_ID = "host-external-id-0123456789";
const directories: string[] = [];
const stores: HostStore[] = [];
afterEach(() => {
  for (const store of stores.splice(0)) store.close();
  for (const directory of directories.splice(0))
    rmSync(directory, { recursive: true, force: true });
});

async function host(
  logFailure: { at?: "sts" | "describe" | "events" } = {},
  eventPage?: (command: DescribeStackEventsCommand) => {
    StackEvents: StackEvent[];
    NextToken?: string;
  },
) {
  const data = mkdtempSync(join(tmpdir(), "tenka-cloudformation-"));
  directories.push(data);
  const store = new HostStore(new Database(join(data, "host.sqlite")));
  stores.push(store);
  const aws = new FakeAws();
  const sts = {
    send: async (command: unknown) => {
      if (logFailure.at === "sts") throw new Error("STS unavailable: secret-credential");
      return aws.sts.send(command);
    },
  };
  const engine = new CloudFormationEngine(root, {
    simulatorEndpoint: SIMULATOR_ENDPOINT,
    ssm: noSsm,
    region: "ap-northeast-1",
    externalId: EXTERNAL_ID,
    operatorAccountId: async () => OPERATOR_ACCOUNT,
    sts: sts as never,
    cloudFormation: ((credentials: Parameters<typeof aws.cloudFormation>[0]) => ({
      send: async (command: unknown) => {
        if (
          (logFailure.at === "describe" && command instanceof DescribeStacksCommand) ||
          (logFailure.at === "events" && command instanceof DescribeStackEventsCommand)
        )
          throw new Error("CloudFormation unavailable: secret-credential");
        if (eventPage && command instanceof DescribeStackEventsCommand) return eventPage(command);
        return aws.cloudFormation(credentials).send(command);
      },
    })) as never,
    team: (job) => store.team(job.teamId),
    sleep: async () => undefined,
    pollIntervalMs: 0,
    timeoutMs: 60_000,
  });
  const service = new HostingService(store, engine, HOST_KEY);
  service.accountConnection = {
    region: "ap-northeast-1",
    operatorAccountId: OPERATOR_ACCOUNT,
    externalId: EXTERNAL_ID,
    verify: async (accountId, roleName) => {
      await aws.sts.send(
        new (await import("@aws-sdk/client-sts")).AssumeRoleCommand({
          RoleArn: `arn:aws:iam::${accountId}:role/${roleName}`,
          ExternalId: EXTERNAL_ID,
          RoleSessionName: "test-verify",
        }),
      );
    },
  };
  const token = await loginAdmin(service);
  const admin = (method: string, path: string, body: Record<string, unknown> = {}) =>
    service.admin(apiRequest({ method, path, token, body }));
  for (const [awsAccountId, competitorRoleName] of [
    [SIMULATOR_ACCOUNT, "Agreed-Role"],
    ["222222222222", "TenkaCloud-local-host-deploy-Role"],
  ]) {
    await admin("POST", "/admin/competitor-accounts", { awsAccountId, competitorRoleName });
    await admin("POST", `/admin/competitor-accounts/${awsAccountId}/verify`);
  }
  return { data, store, aws, engine, service, admin, adminToken: token };
}

// The Simulator has one account, so every team that deploys shares it.
const TEAM_A = { internalSlug: "team-a", awsAccountId: SIMULATOR_ACCOUNT };
const TEAMS = [TEAM_A, { internalSlug: "team-b", awsAccountId: SIMULATOR_ACCOUNT }];

async function createEvent(
  admin: (method: string, path: string, body?: Record<string, unknown>) => Promise<ApiResponse>,
  teams = TEAMS,
) {
  const created = await admin("POST", "/events", {
    name: "cloud rehearsal",
    teams,
    problems: [{ problemId: "hello-world" }],
  });
  expect(created.status).toBe(201);
  return (created.body as { eventId: string }).eventId;
}

test("deploys each team its own stack through the registered role and tears it down", async () => {
  const { store, aws, engine, service, admin } = await host();
  const eventId = await createEvent(admin);
  const verifications = aws.assumed.length;

  expect((await admin("POST", `/events/${eventId}/deploy`)).status).toBe(202);
  await service.drain();

  const jobs = store.jobs(eventId);
  expect(jobs.map((job) => job.status)).toEqual(["COMPLETE", "COMPLETE"]);
  expect(new Set(aws.assumed.slice(verifications).map((input) => input.RoleArn))).toEqual(
    new Set([`arn:aws:iam::${SIMULATOR_ACCOUNT}:role/Agreed-Role`]),
  );
  // Teams share an account, so only the stack's name and ownership tag keep them apart.
  expect(new Set(aws.created.map((input) => input.StackName)).size).toBe(2);
  expect(aws.created.map((input) => input.Tags?.[0]?.Value).sort()).toEqual(
    jobs.map((job) => job.jobId).sort(),
  );
  expect(aws.assumed.every((input) => input.ExternalId === EXTERNAL_ID)).toBe(true);

  const template = readFileSync(
    join(root, "problems/challenges/hello-world/template.yaml"),
    "utf8",
  );
  const teamA = aws.created.find((input) =>
    String(input.StackName).startsWith("tc-hello-world-team-a-"),
  );
  const jobA = jobs.find((job) => store.team(job.teamId).internalSlug === "team-a");
  expect(teamA?.StackName).toBe(`tc-hello-world-team-a-${jobA?.jobId.slice(-12).toLowerCase()}`);
  expect(teamA?.TemplateBody).toBe(template);
  expect(teamA?.Capabilities).toEqual(["CAPABILITY_NAMED_IAM"]);
  const parameters = Object.fromEntries(
    (teamA?.Parameters ?? []).map((p) => [p.ParameterKey, p.ParameterValue]),
  );
  expect(parameters.NamePrefix).toBe(teamA?.StackName);
  expect(parameters.TenkaCloudAccountId).toBe(OPERATOR_ACCOUNT);
  expect(parameters.ExternalId).toBe(jobA?.jobId);
  expect(parameters.FlagSeed).toMatch(/^[A-Za-z0-9]{32}$/u);

  if (!jobA) throw new Error("team-a job missing");
  expect(() => engine.surface(jobA)).toThrow(
    "AWS console access is unavailable in simulator mode.",
  );
  const view = await engine.view({
    event: store.event(eventId),
    team: store.team(jobA.teamId),
    jobs: [jobA],
    now: Date.now(),
  });
  expect(view.problems).toMatchObject([
    { problemId: "hello-world", awsAccountId: SIMULATOR_ACCOUNT, region: "ap-northeast-1" },
  ]);
  expect((view.problems as { stackOutputs: unknown }[])[0]?.stackOutputs).toEqual({
    ParameterName: fakeParameter(String(teamA?.StackName)),
  });

  expect((await admin("DELETE", `/events/${eventId}`)).status).toBe(202);
  await service.drain();
  expect(store.jobs(eventId).map((job) => job.status)).toEqual(["DELETED", "DELETED"]);
  expect(aws.deleted.sort()).toEqual(aws.stacks.map((stack) => stack.stackId).sort());
  expect(aws.stacks.every((stack) => stack.status === "DELETE_COMPLETE")).toBe(true);
});

test("HTTP refuses cloud stop before accepting work, and recovery keeps an old retained stack", async () => {
  const { data, store, aws, engine, service, admin, adminToken } = await host();
  const eventId = await createEvent(admin, [TEAM_A]);
  expect((await admin("POST", `/events/${eventId}/deploy`)).status).toBe(202);
  await service.drain();
  seedLegacyAudit(store);
  rejectLegacyAuditWrites(store);
  const legacy = legacyAuditSnapshot(store);
  const before = store.jobs(eventId)[0];
  if (!before) throw new Error("Expected a deployed cloud job.");
  expect(before.status).toBe("COMPLETE");
  const stack = aws.stacks[0] ? { ...aws.stacks[0] } : undefined;
  if (!stack) throw new Error("Expected a retained cloud stack.");
  const listener = await startHttpHost({
    kind: "admin",
    hostname: "127.0.0.1",
    port: 0,
    staticRoot: data,
    service,
  });
  try {
    const path = `/api/events/${eventId}/deployments/${before.jobId}/stop`;
    const detail = await fetch(`${listener.origin}/api/events/${eventId}`, {
      headers: { authorization: `Bearer ${adminToken}` },
    });
    expect(detail.status).toBe(200);
    const view = (await detail.json()) as {
      deploymentsByProblem: Record<string, { stopSupported: boolean }[]>;
    };
    expect(view.deploymentsByProblem["hello-world"]?.[0]?.stopSupported).toBe(false);

    const refused = await fetch(`${listener.origin}${path}`, {
      method: "POST",
      headers: { authorization: `Bearer ${adminToken}`, "content-type": "application/json" },
      body: "{}",
    });
    expect(refused.status).toBe(409);
    expect((await refused.json()) as { message: string }).toMatchObject({
      message: "This environment cannot be paused. Tear it down instead.",
    });
    await service.drain();
    expect(store.job(before.jobId)).toEqual(before);
    expect(store.event(eventId).status).toBe("READY");
    expect(aws.stacks[0]).toEqual(stack);
    expect(aws.deleted).toEqual([]);
    // A prior version persisted an invalid cloud stop intent in the business job row.
    store.transaction(() => store.putJob({ ...before, operation: "stop" }));
    await new HostingService(store, engine, HOST_KEY).recover();
    expect(store.job(before.jobId)).toEqual(before);
    expect(aws.stacks[0]).toEqual(stack);
    expect(aws.deleted).toEqual([]);
    expect(legacyAuditSnapshot(store)).toEqual(legacy);
  } finally {
    await listener.close();
  }
});

test("a stack that rolls back fails the job with CloudFormation's reason and is still removed", async () => {
  const { store, aws, service, admin } = await host();
  aws.createOutcome = "rollback";
  const eventId = await createEvent(admin);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();

  const [job] = store.jobs(eventId);
  expect(job?.status).toBe("FAILED");
  expect(job?.error).toContain("ROLLBACK_COMPLETE: The following resource(s) failed");

  await admin("DELETE", `/events/${eventId}`);
  await service.drain();
  expect(store.jobs(eventId).map((each) => each.status)).toEqual(["DELETED", "DELETED"]);
  expect(aws.stacks.every((stack) => stack.status === "DELETE_COMPLETE")).toBe(true);
});

test("a stack whose CreateStack response was lost is found by name and removed", async () => {
  const { store, aws, service, admin } = await host();
  aws.createOutcome = "lost-response";
  const eventId = await createEvent(admin);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();
  expect(store.jobs(eventId).map((job) => job.status)).toEqual(["FAILED", "FAILED"]);
  expect(aws.stacks).toHaveLength(2);

  await admin("DELETE", `/events/${eventId}`);
  await service.drain();
  expect(aws.stacks.every((stack) => stack.status === "DELETE_COMPLETE")).toBe(true);
});

test.each(["missing", "blank"] as const)(
  "a %s flag output fails deployment and retry replaces the owned stack",
  async (flagOutput) => {
    const { store, aws, service, admin } = await host();
    aws.flagOutput = flagOutput;
    const eventId = await createEvent(admin, [TEAM_A]);
    await admin("POST", `/events/${eventId}/deploy`);
    await service.drain();
    expect(store.event(eventId).status).toBe("DEPLOYING");
    expect(store.jobs(eventId)[0]?.status).toBe("FAILED");
    expect(store.jobs(eventId)[0]?.error).toContain("has no ParameterValue flag output");

    aws.flagOutput = "flag";
    await admin("POST", `/events/${eventId}/deploy`, { retryFailedOnly: true });
    await service.drain();
    expect(store.event(eventId).status).toBe("READY");
    expect(store.jobs(eventId)[0]?.status).toBe("COMPLETE");
    expect(aws.stacks.map((stack) => stack.status)).toEqual(["DELETE_COMPLETE", "CREATE_COMPLETE"]);
  },
);

test("two events can use the same team account and slug without sharing a stack", async () => {
  const { store, aws, service, admin } = await host();
  const first = await createEvent(admin);
  const second = await createEvent(admin);
  for (const eventId of [first, second]) {
    await admin("POST", `/events/${eventId}/deploy`);
    await service.drain();
    expect(store.jobs(eventId).map((job) => job.status)).toEqual(["COMPLETE", "COMPLETE"]);
  }
  expect(new Set(aws.created.map((input) => input.StackName)).size).toBe(4);
  const firstIds = new Set(
    store.jobs(first).map((job) => (JSON.parse(job.unit ?? "{}") as { stackId: string }).stackId),
  );
  await admin("DELETE", `/events/${first}`);
  await service.drain();
  expect(new Set(aws.deleted)).toEqual(firstIds);
  expect(
    aws.stacks.filter((stack) => !firstIds.has(stack.stackId)).map((stack) => stack.status),
  ).toEqual(["CREATE_COMPLETE", "CREATE_COMPLETE"]);
});

test("an unowned stack with the reserved name is neither scored nor deleted", async () => {
  for (const tags of [[], [{ Key: "tenkacloud:job", Value: "another-job" }]]) {
    const { store, aws, engine, service, admin } = await host();
    aws.beforeCreate = (input) => {
      aws.seedStack(String(input.StackName), tags);
    };
    const eventId = await createEvent(admin, [TEAM_A]);
    await admin("POST", `/events/${eventId}/deploy`);
    await service.drain();
    const [job] = store.jobs(eventId);
    if (!job) throw new Error("Expected a deployment job.");
    expect(job.status).toBe("FAILED");
    await expect(
      engine.submit(
        {
          event: store.event(eventId),
          team: store.team(job.teamId),
          jobs: [job],
          now: Date.now(),
        },
        { problemId: "hello-world", flag: "TC{guess}" },
      ),
    ).rejects.toMatchObject({ status: 409, kind: "not_deployed" });
    await admin("DELETE", `/events/${eventId}`);
    await service.drain();
    expect(aws.deleted).toEqual([]);
    expect(aws.stacks.map((stack) => stack.status)).toEqual(["CREATE_COMPLETE"]);
    expect(store.jobs(eventId)[0]?.status).toBe("DELETED");
  }
});

test("recovery refuses a recorded stack whose ownership tag changed", async () => {
  const { store, aws, engine, service, admin } = await host();
  const eventId = await createEvent(admin, [TEAM_A]);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();
  const [stack] = aws.stacks;
  if (!stack) throw new Error("Expected a stack.");
  stack.tags = [{ Key: "tenkacloud:job", Value: "another-job" }];

  await new HostingService(store, engine, HOST_KEY).recover();
  expect(store.jobs(eventId)[0]?.status).toBe("FAILED");
  expect(store.jobs(eventId)[0]?.error).toContain("does not belong");
  await admin("DELETE", `/events/${eventId}`);
  await service.drain();
  expect(aws.deleted).toEqual([]);
  expect(stack.status).toBe("CREATE_COMPLETE");
});

test("an event with a cloud problem requires every team's AWS account", async () => {
  const { admin } = await host();
  const creating = admin("POST", "/events", {
    name: "missing account",
    teams: [{ internalSlug: "team-a" }],
    problems: [{ problemId: "hello-world" }],
  });
  await expect(creating).rejects.toMatchObject({
    status: 422,
    message: "Team team-a needs a registered AWS account.",
  });
});

test("registered roles are verified and pinned to event teams; assigned accounts cannot be deleted", async () => {
  const { admin, store } = await host();
  const listed = await admin("GET", "/admin/competitor-accounts");
  expect(
    (listed.body as { items: { verified: boolean }[] }).items.map((item) => item.verified),
  ).toEqual([true, true]);
  await expect(
    admin("POST", "/events", {
      name: "role override",
      teams: [{ ...TEAMS[0], awsRoleName: "Administrator" }],
      problems: [{ problemId: "hello-world" }],
    }),
  ).rejects.toMatchObject({ status: 422 });
  await expect(
    admin("POST", "/admin/competitor-accounts", {
      awsAccountId: "333333333333",
      region: "us-east-1",
    }),
  ).rejects.toMatchObject({ status: 422 });
  await admin("POST", "/admin/competitor-accounts", {
    awsAccountId: "333333333333",
    competitorRoleName: "Custom-Role",
  });
  await expect(
    admin("POST", "/events", {
      name: "unverified",
      teams: [{ internalSlug: "third", awsAccountId: "333333333333" }],
      problems: [{ problemId: "hello-world" }],
    }),
  ).rejects.toMatchObject({ status: 422 });
  await admin("POST", "/admin/competitor-accounts/333333333333/verify");
  expect((await admin("DELETE", "/admin/competitor-accounts/333333333333")).status).toBe(200);
  const eventId = await createEvent(admin, [
    TEAM_A,
    { internalSlug: "team-b", awsAccountId: "222222222222" },
  ]);
  expect(store.teams(eventId).map((team) => team.aws?.roleName)).toEqual([
    "Agreed-Role",
    "TenkaCloud-local-host-deploy-Role",
  ]);
  await expect(
    admin("DELETE", `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}`),
  ).rejects.toMatchObject({ status: 409 });
});

test("failed re-verification revokes eligibility without exposing SDK error text", async () => {
  const { admin, store, service } = await host();
  const connection = service.accountConnection;
  if (!connection) throw new Error("account connection missing");
  service.accountConnection = {
    ...connection,
    verify: async () => {
      throw new Error("AWS secret credential should never appear in API output");
    },
  };
  await expect(
    admin("POST", `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}/verify`),
  ).rejects.toMatchObject({
    status: 422,
    message:
      "Could not verify the competitor role. Check the account, role, ExternalId, and operator trust.",
  });
  expect(store.account(SIMULATOR_ACCOUNT)).toMatchObject({ verified: false });
  expect(store.account(SIMULATOR_ACCOUNT).verifiedAt).toBeUndefined();
  await expect(
    admin("POST", "/events", {
      name: "rejected after failed check",
      teams: [TEAM_A],
      problems: [{ problemId: "hello-world" }],
    }),
  ).rejects.toMatchObject({ status: 422 });
});

test("a revoked Admin session cannot save a pending verification result", async () => {
  const { store, service } = await host();
  const connection = service.accountConnection;
  if (!connection) throw new Error("account connection missing");
  let finish: (() => void) | undefined;
  let started: (() => void) | undefined;
  const verificationStarted = new Promise<void>((resolve) => {
    started = resolve;
  });
  service.accountConnection = {
    ...connection,
    verify: () => {
      started?.();
      return new Promise<void>((resolve) => {
        finish = resolve;
      });
    },
  };
  const session = await service.admin(
    apiRequest({
      method: "POST",
      path: "/host/login",
      token: "",
      body: { key: store.rotateLocalOrganizerKey() },
    }),
  );
  const pendingAdmin = session.body as { idToken: string; refreshToken: string };
  const pending = service.admin(
    apiRequest({
      method: "POST",
      path: `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}/verify`,
      token: pendingAdmin.idToken,
    }),
  );
  await verificationStarted;
  store.revokeSession(pendingAdmin.refreshToken);
  if (!finish) throw new Error("verification did not start");
  finish();
  await expect(pending).rejects.toMatchObject({ status: 401 });
});

test("recovery marks a job failed when its stack was deleted outside the host", async () => {
  const { store, aws, engine, service, admin } = await host();
  const eventId = await createEvent(admin);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();
  for (const stack of aws.stacks) stack.status = "DELETE_COMPLETE";

  await new HostingService(store, engine, HOST_KEY).recover();
  const recovered = store.jobs(eventId);
  expect(recovered.map((job) => job.status)).toEqual(["FAILED", "FAILED"]);
  expect(recovered[0]?.error).toContain("is gone");
});

test("participant deployment logs use only their own retained stack and reject another team's job", async () => {
  const { store, aws, service, admin } = await host();
  const eventId = await createEvent(admin);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();
  const [own, other] = store.jobs(eventId);
  if (!own || !other) throw new Error("Expected both deployed jobs.");
  const token = store.team(own.teamId).loginKey;
  const request = (jobId: string) =>
    apiRequest({
      method: "GET",
      path: "/portal/me/deploy-logs",
      token,
      query: new URLSearchParams({ jobId }),
    });
  const result = await asTeam(service, request(own.jobId));
  expect(result.status).toBe(200);
  const body = result.body as { jobId: string; complete: boolean; entries: { message: string }[] };
  expect(body.jobId).toBe(own.jobId);
  expect(body.complete).toBe(true);
  expect(body.entries).toHaveLength(1);
  expect(body.entries[0]?.message).toContain("CREATE_COMPLETE");
  expect(JSON.stringify(body)).not.toContain("TC{");
  await expect(asTeam(service, request(other.jobId))).rejects.toMatchObject({ status: 403 });
  const stack = aws.stacks.find((entry) => entry.tags.some((tag) => tag.Value === own.jobId));
  if (!stack) throw new Error("Expected owned stack.");
  stack.tags = [{ Key: "tenkacloud:job", Value: other.jobId }];
  await expect(asTeam(service, request(own.jobId))).rejects.toThrow("does not belong");
});

test.each(["sts", "describe", "events"] as const)(
  "participant view retains problem and score when deployment logs fail at %s",
  async (at) => {
    const logFailure: { at?: "sts" | "describe" | "events" } = {};
    const { store, service, admin } = await host(logFailure);
    const eventId = await createEvent(admin, [TEAM_A]);
    await admin("POST", `/events/${eventId}/deploy`);
    await service.drain();
    await admin("PATCH", `/events/${eventId}/schedule`, { startNow: true });
    const [job] = store.jobs(eventId);
    if (!job) throw new Error("Expected a deployed job.");
    const team = store.team(job.teamId);
    store.putTeam({
      ...team,
      scoreEvents: [
        {
          jobId: job.jobId,
          problemId: job.problemId,
          source: "flag",
          points: 37,
          result: "ok",
          occurredAt: new Date().toISOString(),
        },
      ],
    });
    const request = (path: string, query = new URLSearchParams()) =>
      apiRequest({ method: "GET", path, token: team.loginKey, query });
    const before = await asTeam(service, request("/portal/me"));
    const expected = (before.body as { problems: ParticipantProblemView[] }).problems[0];
    expect(expected?.score).toBe(37);
    expect(expected?.instructions).toBeTruthy();
    logFailure.at = at;
    const response = await asTeam(service, request("/portal/me"));
    expect(response.status).toBe(200);
    const problem = (response.body as { problems: ParticipantProblemView[] }).problems[0];
    expect(problem).toMatchObject({
      problemId: job.problemId,
      instructions: expected?.instructions,
      score: 37,
      status: "COMPLETE",
      stackOutputs: expected?.stackOutputs,
      deployLog: { entries: [], error: "unavailable" },
    });
    expect(JSON.stringify(response.body)).not.toContain("secret-credential");
    await expect(
      asTeam(service, request("/portal/me/deploy-logs", new URLSearchParams({ jobId: job.jobId }))),
    ).rejects.toThrow("unavailable");
    delete logFailure.at;
    const recovered = await asTeam(service, request("/portal/me"));
    expect(
      (recovered.body as { problems: ParticipantProblemView[] }).problems[0]?.deployLog,
    ).toEqual(expected?.deployLog);
  },
);

test("participant log endpoint paginates every aggregated event before following the provider cursor", async () => {
  const requestedTokens: (string | undefined)[] = [];
  const { store, service, admin } = await host({}, (command) => {
    requestedTokens.push(command.input.NextToken);
    const later = command.input.NextToken === "provider-next";
    if (command.input.NextToken && !later) throw new Error("Unexpected provider cursor.");
    return {
      StackEvents: Array.from({ length: later ? 7 : 251 }, (_, index) => ({
        StackId: command.input.StackName,
        StackName: "stack",
        EventId: `${later ? "later" : "first"}-${index}`,
        Timestamp: new Date((index + (later ? 251 : 0)) * 1000),
        LogicalResourceId: `Resource${index + (later ? 251 : 0)}`,
        ResourceType: "AWS::SSM::Parameter",
        ResourceStatus: "CREATE_COMPLETE",
      })),
      ...(later ? {} : { NextToken: "provider-next" }),
    };
  });
  const eventId = await createEvent(admin, [TEAM_A]);
  await admin("POST", `/events/${eventId}/deploy`);
  await service.drain();
  const [job] = store.jobs(eventId);
  if (!job) throw new Error("Expected a deployed job.");
  const token = store.team(job.teamId).loginKey;
  const read = (nextToken?: string, limit = "37") =>
    asTeam(
      service,
      apiRequest({
        method: "GET",
        path: "/portal/me/deploy-logs",
        token,
        query: new URLSearchParams({
          jobId: job.jobId,
          limit,
          ...(nextToken ? { nextToken } : {}),
        }),
      }),
    );
  const entries: { id: string; message: string }[] = [];
  let nextToken: string | undefined;
  requestedTokens.length = 0;
  for (let index = 0; index < 8; index++) {
    const response = await read(nextToken);
    expect(response.status).toBe(200);
    const body = response.body as { entries: typeof entries; nextToken?: string };
    expect(body.entries.length).toBeLessThanOrEqual(37);
    entries.push(...body.entries);
    nextToken = body.nextToken;
    if (index < 7) expect(nextToken).toBeDefined();
  }
  expect(nextToken).toBeUndefined();
  expect(entries).toHaveLength(258);
  expect(new Set(entries.map((entry) => entry.id)).size).toBe(258);
  expect(entries.at(-1)?.message).toContain("Resource257");
  expect(requestedTokens).toEqual([...Array.from({ length: 7 }, () => undefined), "provider-next"]);
  const forged = Buffer.from(JSON.stringify({ jobId: job.jobId, offset: 252 })).toString(
    "base64url",
  );
  await expect(read(forged)).rejects.toMatchObject({ status: 400, kind: "invalid_next_token" });
  await expect(read(undefined, "101")).rejects.toMatchObject({
    status: 400,
    kind: "invalid_limit",
  });
});
