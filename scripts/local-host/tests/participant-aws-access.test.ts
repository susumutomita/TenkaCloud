import { afterEach, expect, mock, test } from "bun:test";
import { z } from "zod";
import { SIMULATOR_ACCOUNT } from "../simulator-bootstrap";
import { SIMULATOR_ENDPOINT } from "./fake-aws";
import { CONSOLE_URL, createParticipantAwsFixture } from "./participant-aws-fixture";

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
});
async function fixture(withAws = true) {
  const fixture = await createParticipantAwsFixture({ withAws });
  cleanups.push(fixture.close);
  return fixture;
}

test("console and CLI issue only the authenticated team's retained viewer role", async () => {
  const f = await fixture();
  const response = await f.access();
  expect(response.status).toBe(200);
  expect(response.headers.get("cache-control")).toBe("no-store");
  expect(response.headers.get("referrer-policy")).toBe("no-referrer");
  expect(response.body.loginUrl).toBe(CONSOLE_URL);
  expect(
    f.calls.map(({ stage, input }) => ({
      stage,
      role: input.RoleArn,
      external: input.ExternalId,
      seconds: input.DurationSeconds,
      session: input.RoleSessionName,
    })),
  ).toEqual([
    {
      stage: "competitor",
      role: `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/TenkaCloud-CompetitorDeploy-Role`,
      external: "host-external-id-0123456789",
      seconds: 3600,
      session: `tc-${f.alpha.team.teamId.slice(-10)}-${f.alpha.job.jobId}`,
    },
    {
      stage: "participant_viewer",
      role: `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/hello-world-viewer-0`,
      external: f.alpha.job.jobId,
      seconds: 3600,
      session: `tc-${f.alpha.team.teamId.slice(-10)}-${f.alpha.job.jobId}`,
    },
  ]);
  expect(f.issued).toEqual([
    {
      credentials: {
        accessKeyId: "participant_viewer-access",
        secretAccessKey: "participant_viewer-secret",
        sessionToken: "participant_viewer-token",
        expiration: f.expiry,
      },
      parameterName: "/tc-hello-world-team-0/hello",
      region: "ap-northeast-1",
    },
  ]);
  const cli = await f.access("cli", f.beta.job.jobId, f.beta.team.loginKey);
  expect(cli.status).toBe(200);
  expect(cli.body).toEqual({
    credentials: {
      accessKeyId: "participant_viewer-access",
      secretAccessKey: "participant_viewer-secret",
      sessionToken: "participant_viewer-token",
      expiration: f.expiry.toISOString(),
      region: "ap-northeast-1",
      awsAccountId: SIMULATOR_ACCOUNT,
      simulator: true,
      endpointUrl: SIMULATOR_ENDPOINT,
    },
  });
  expect(f.issued).toHaveLength(1);
  expect(f.calls.at(-1)?.input.RoleArn).toBe(
    `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/hello-world-viewer-1`,
  );
  expect(f.logs).toEqual([]);
});

test("authentication, job ownership and request-selected targets cannot be bypassed", async () => {
  const f = await fixture();
  expect((await f.access("console", f.alpha.job.jobId, "invalid-key")).status).toBe(401);
  expect((await f.access("console", f.beta.job.jobId)).status).toBe(403);
  for (const query of [
    "jobId=bad",
    `jobId=${f.alpha.job.jobId}&jobId=${f.beta.job.jobId}`,
    `jobId=${f.alpha.job.jobId}&roleArn=arn:aws:iam::111111111111:role/Admin`,
    `jobId=${f.alpha.job.jobId}&destination=https://evil.example/`,
    `jobId=${f.alpha.job.jobId}&accountId=222222222222`,
  ])
    expect((await f.get(`/api/portal/me/console-signin-url?${query}`)).status).toBe(400);
  expect(f.calls).toHaveLength(0);
});

for (const status of [
  "PENDING",
  "IN_PROGRESS",
  "FAILED",
  "STOPPED",
  "DELETING",
  "DELETED",
] as const) {
  test(`a ${status} environment cannot issue credentials`, async () => {
    const f = await fixture();
    f.store.putJob({ ...f.alpha.job, status });
    expect((await f.access("cli")).status).toBe(409);
    expect(f.calls).toHaveLength(0);
  });
}

test("an unconfigured cloud host does not advertise AWS or issue credentials", async () => {
  const disabled = await fixture(false);
  expect((await disabled.get("/runtime-config.json")).body.hasAws).toBe(false);
  expect((await disabled.access()).status).toBe(503);
  const enabled = await fixture();
  expect((await enabled.get("/runtime-config.json")).body.hasAws).toBe(true);
});

for (const stage of ["competitor", "participant_viewer", "console"] as const) {
  test(`ending the event while ${stage} is pending withholds console access`, async () => {
    const f = await fixture();
    f.controls.before = async (current) => {
      if (current === stage) expect((await f.admin("/end")).status).toBe(200);
    };
    const response = await f.access();
    expect(response.status).toBe(409);
    expect(response.body.error).toBe("scoring_ended");
    expect("loginUrl" in response.body).toBe(false);
  });
}

for (const mutation of ["key", "lock", "expiry", "operation", "unit", "team"] as const) {
  test(`key rotation, lock, expiry and job changes during STS all revoke the pending exchange: ${mutation}`, async () => {
    const f = await fixture();
    const mutations = {
      key: async () =>
        expect((await f.admin(`/teams/${f.alpha.team.teamId}/rotate-login-key`)).status).toBe(200),
      lock: async () => expect((await f.admin("/lock-scoring")).status).toBe(200),
      expiry: () => f.store.putEvent({ ...f.store.event(f.eventId), expiresAt: 1 }),
      operation: () => f.store.putJob({ ...f.alpha.job, operation: "teardown" }),
      unit: () => f.store.putJob({ ...f.alpha.job, unit: "{}" }),
      team: () =>
        f.store.putTeam({
          ...f.alpha.team,
          aws: { ...f.alpha.team.aws, accountId: "333333333333" },
        }),
    };
    f.controls.before = async (stage) => {
      if (stage === "competitor") await mutations[mutation]();
    };
    const response = await f.access("cli");
    expect(response.status).toBe(mutation === "key" ? 401 : 409);
    expect("credentials" in response.body).toBe(false);
    expect(f.calls).toHaveLength(1);
  });
}

for (const output of [
  undefined,
  "arn:aws:iam::222222222222:role/viewer",
  `arn:aws-us-gov:iam::${SIMULATOR_ACCOUNT}:role/viewer`,
  `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/TenkaCloud-CompetitorDeploy-Role`,
  "https://evil.example",
]) {
  test(`malformed, cross-account and deploy-role viewer targets fail before STS: ${String(output)}`, async () => {
    const f = await fixture();
    const unit = z.record(z.string(), z.unknown()).parse(JSON.parse(f.alpha.job.unit ?? "null"));
    f.store.putJob({
      ...f.alpha.job,
      unit: JSON.stringify({ ...unit, outputs: { ParticipantViewerRoleArn: output } }),
    });
    expect((await f.access()).status).toBe(409);
    expect(f.calls).toHaveLength(0);
  });
}

for (const stage of ["competitor", "participant_viewer"] as const) {
  for (const failure of ["failed", "missing", "expired"] as const) {
    test(`${stage} ${failure} credentials never expose SDK diagnostics`, async () => {
      const f = await fixture();
      f.controls[failure] = stage;
      const response = await f.access("cli");
      expect(response.status).toBe(500);
      expect(response.body.error).toBe("assume_role_failed");
      expect(response.body.stage).toBe(stage);
      expect(JSON.stringify(response.body)).not.toContain("LEAKED_SECRET");
      expect(f.logs).toEqual([]);
      expect(f.issued).toEqual([]);
    });
  }
}

const EVENT_GATE_CHANGES = [
  { startsAt: undefined },
  { startsAt: new Date(Date.now() + 60_000).toISOString() },
  { scoringLocked: true },
  { expiresAt: 1 },
  { endsAt: new Date(Date.now() - 1000).toISOString() },
  { status: "TEARDOWN" as const },
  { status: "ARCHIVED" as const },
];
for (const change of EVENT_GATE_CHANGES) {
  test(`event start, lock, expiry and teardown gates prevent AWS calls: ${JSON.stringify(change)}`, async () => {
    const f = await fixture();
    f.store.putEvent({ ...f.store.event(f.eventId), ...change });
    const response = await f.access();
    expect(response.status).toBe(409);
    expect(f.calls).toHaveLength(0);
  });
}

for (const unit of [
  "{",
  "null",
  "{}",
  JSON.stringify({
    kind: "cloudformation",
    accountId: SIMULATOR_ACCOUNT,
    roleArn: `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/TenkaCloud-CompetitorDeploy-Role`,
    region: "ap-northeast-1.evil.example",
    outputs: { ParticipantViewerRoleArn: `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/viewer` },
  }),
]) {
  test(`corrupt units and injected region destinations fail before AWS calls: ${unit.slice(0, 40)}`, async () => {
    const f = await fixture();
    f.store.putJob({ ...f.alpha.job, unit });
    expect((await f.access()).status).toBe(409);
    expect(f.calls).toHaveLength(0);
    expect(f.logs).toEqual([]);
  });
}

test("a Simulator without participant Console access refuses it before STS and keeps CLI access", async () => {
  const f = await createParticipantAwsFixture({ simulatorConsole: null });
  cleanups.push(f.close);
  const consoleResponse = await f.access("console");
  expect(consoleResponse.status).toBe(409);
  expect(consoleResponse.body.error).toBe("console_unavailable");
  expect(f.calls).toHaveLength(0);
  const cli = await f.access("cli");
  expect(cli.status).toBe(200);
  expect(cli.body.credentials).toMatchObject({
    simulator: true,
    endpointUrl: SIMULATOR_ENDPOINT,
  });
});

test("Simulator Console uses only the current team's retained parameter and viewer session", async () => {
  const issued: unknown[] = [];
  const f = await createParticipantAwsFixture({
    simulatorConsole: async (input, assertCurrent) => {
      assertCurrent();
      issued.push(input);
      return "http://127.0.0.1:4566/_simulator/login#handoff=synthetic";
    },
  });
  cleanups.push(f.close);
  const response = await f.access("console");
  expect(response.status).toBe(200);
  expect(issued).toEqual([
    {
      credentials: {
        accessKeyId: "participant_viewer-access",
        secretAccessKey: "participant_viewer-secret",
        sessionToken: "participant_viewer-token",
        expiration: f.expiry,
      },
      parameterName: "/tc-hello-world-team-0/hello",
      region: "ap-northeast-1",
    },
  ]);
  expect((await f.access("console", f.beta.job.jobId)).status).toBe(403);
  expect(issued).toHaveLength(1);
  const view = await f.get("/api/portal/me");
  const problems = z
    .array(z.object({ consoleKind: z.string(), accessCapabilities: z.array(z.string()) }))
    .parse(view.body.problems);
  expect(problems[0]).toMatchObject({
    consoleKind: "simulator",
    accessCapabilities: ["console", "cli-credentials"],
  });
});

test("ending the event during Simulator handoff withholds its one-time URL", async () => {
  const f = await createParticipantAwsFixture({
    simulatorConsole: async () => {
      await end();
      return "http://127.0.0.1:4566/_simulator/login#handoff=must-not-escape";
    },
  });
  cleanups.push(f.close);
  const end = () => f.admin("/end");
  const response = await f.access("console");
  expect(response.status).toBe(409);
  expect(response.body.error).toBe("scoring_ended");
  expect(JSON.stringify(response.body)).not.toContain("must-not-escape");
});

const instanceView = (body: unknown) =>
  z
    .array(z.object({ consoleKind: z.string(), accessCapabilities: z.array(z.string()) }))
    .parse((body as { problems: unknown }).problems)[0];

test("a Simulator that opens servers issues the console from the team's own InstanceId", async () => {
  const issued: unknown[] = [];
  const f = await createParticipantAwsFixture({
    simulatorInstanceConsole: true,
    instanceTarget: true,
    simulatorConsole: async (input, assertCurrent) => {
      assertCurrent();
      issued.push(input);
      return "http://127.0.0.1:4566/_simulator/login#handoff=synthetic";
    },
  });
  cleanups.push(f.close);
  expect(instanceView((await f.get("/api/portal/me")).body)).toMatchObject({
    consoleKind: "simulator",
    accessCapabilities: ["console", "cli-credentials"],
  });
  expect((await f.access("console")).status).toBe(200);
  expect(issued).toMatchObject([{ instanceId: "i-0abc0000def", region: "ap-northeast-1" }]);
  expect(issued[0]).not.toHaveProperty("parameterName");
  expect((await f.access("console", f.beta.job.jobId)).status).toBe(403);
  expect(issued).toHaveLength(1);
});

for (const status of ["PENDING", "FAILED", "STOPPED", "DELETING", "DELETED"] as const) {
  test(`a ${status} environment issues no server console`, async () => {
    const issue = mock(async () => "http://127.0.0.1:4566/_simulator/login#handoff=x");
    const f = await createParticipantAwsFixture({
      simulatorInstanceConsole: true,
      instanceTarget: true,
      simulatorConsole: issue,
    });
    cleanups.push(f.close);
    f.store.putJob({ ...f.alpha.job, status });
    expect((await f.access("console")).status).toBe(409);
    expect(issue).not.toHaveBeenCalled();
  });
}

test("a Simulator that cannot open servers offers and issues no console for a server", async () => {
  const issue = mock(async () => "http://127.0.0.1:4566/_simulator/login#handoff=x");
  const f = await createParticipantAwsFixture({
    simulatorInstanceConsole: false,
    instanceTarget: true,
    simulatorConsole: issue,
  });
  cleanups.push(f.close);
  expect(instanceView((await f.get("/api/portal/me")).body)?.accessCapabilities).toEqual([
    "cli-credentials",
  ]);
  const response = await f.access("console");
  expect(response.status).toBe(409);
  expect(issue).not.toHaveBeenCalled();
});

test("a job with neither InstanceId nor ParameterName issues no console", async () => {
  const issue = mock(async () => "http://127.0.0.1:4566/_simulator/login#handoff=x");
  const f = await createParticipantAwsFixture({
    simulatorInstanceConsole: true,
    simulatorConsole: issue,
  });
  cleanups.push(f.close);
  const unit = JSON.parse(f.alpha.job.unit ?? "{}") as { outputs: Record<string, string> };
  delete unit.outputs.ParameterName;
  f.store.putJob({ ...f.alpha.job, unit: JSON.stringify(unit) });
  expect(instanceView((await f.get("/api/portal/me")).body)?.accessCapabilities).toEqual([
    "cli-credentials",
  ]);
  expect((await f.access("console")).status).toBe(409);
  expect(issue).not.toHaveBeenCalled();
});
