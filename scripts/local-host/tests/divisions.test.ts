import { afterEach, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import {
  DIVISION_INSTRUCTION_MAX_LENGTH,
  type TeamDivisionView,
} from "../../../packages/portal-contracts/src/divisions";
import type { LeaderboardResponse } from "../../../packages/portal-contracts/src/index";
import { apiRequest } from "../bench/state-setup";
import { unitOf } from "../cloud-runtime-contract";
import { HostError } from "../model";
import { localOpenApi } from "../openapi";
import { judgeRecovery } from "../recovery-verdict";
import { BATTLE, type DivisionHost, divisionHost, OWN_SERVER } from "./division-fixture";
import { signIn } from "./participant-session";

const hosts: DivisionHost[] = [];
async function host(): Promise<DivisionHost> {
  const created = await divisionHost();
  hosts.push(created);
  return created;
}
afterEach(() => {
  for (const open of hosts.splice(0)) open.close();
});

const INSTRUCTION = "/portal/me/division/instruction";
const ENDPOINT = `/portal/me/problems/${BATTLE}/endpoints/frontend`;
const agentKeyOf = (team: { agentKey?: string }): string => {
  if (!team.agentKey) throw new Error("This team has no agent key.");
  return team.agentKey;
};
const refusal = (response: { status: number; body: Record<string, unknown> }) => [
  response.status,
  response.body.kind,
];

/** Every participant route the host dispatches, read from its source so a new one is included. */
function dispatchedPaths(): string[] {
  const source = readFileSync(new URL("../hosting-domain.ts", import.meta.url), "utf8");
  const literals = source.split('"').filter((text) => text.startsWith("/portal/"));
  const patterns = source
    .split("/^")
    .filter((text) => text.startsWith("\\/portal"))
    .map((text) => text.slice(0, text.indexOf("/u")).replace(/\$$/u, "").replaceAll("\\/", "/"))
    .map((path) => path.replaceAll(/\[a-z0-9\]\[a-z0-9-\]\{0,127\}|\[\^\/\]\+/gu, BATTLE))
    .flatMap((path) => [path.replaceAll(/\([^()]*\)\?/gu, ""), path])
    .map((path) => path.replaceAll(/\(\?:|[()?]/gu, ""));
  const documented = Object.keys(localOpenApi("participant").paths).map((path) =>
    path.replaceAll(/\{[^{}]+\}/gu, BATTLE),
  );
  return [...new Set([...literals, ...patterns, ...documented])]
    .map((path) => (path.endsWith("/") ? `${path}anything` : path))
    .filter((path) => !path.startsWith("/portal/registration/") && path !== "/portal/session");
}

const READABLE = [
  "/portal/me",
  "/portal/me/division",
  "/portal/me/deploy-logs",
  "/portal/me/notifications",
  `/portal/me/problems/${BATTLE}`,
  `/portal/me/problems/${BATTLE}/endpoints`,
  `/portal/me/problems/${BATTLE}/state`,
  "/portal/me/score-events",
  "/portal/leaderboard",
  "/portal/leaderboard/score-events",
];

test("an event fixes its divisions at creation and refuses anything it cannot compare", async () => {
  const f = await host();
  const divisions = { agentModel: "shared model", agentBudget: "10 USD" };
  const team = { internalSlug: "one", division: "ai" };
  const refused = async (
    teams: Parameters<typeof f.create>[0],
    extra: Record<string, unknown>,
    problems?: string[],
  ) => refusal(await f.create(teams, extra, problems));
  expect(await refused([{ internalSlug: "one" }], { divisions })).toEqual([400, "request_failed"]);
  expect(await refused([{ internalSlug: "one", division: "robot" }], { divisions })).toEqual([
    400,
    "request_failed",
  ]);
  expect(await refused([team], {})).toEqual([400, "request_failed"]);
  expect(await refused([team], { divisions: { agentModel: "shared model" } })).toEqual([
    400,
    "request_failed",
  ]);
  expect(await refused([team], { divisions }, [BATTLE, "hello-world"])).toEqual([
    422,
    "division_problem_unsupported",
  ]);
  const catalog = (await f.admin("GET", "/host/catalog")).body.items as {
    problemId: string;
    supportsDivisions?: boolean;
  }[];
  expect(catalog.filter((item) => item.supportsDivisions).map((item) => item.problemId)).toEqual([
    BATTLE,
  ]);

  const { eventId, teams } = await f.prepared();
  expect(teams.map((entry) => [entry.division, entry.agentKey !== undefined])).toEqual([
    ["human", false],
    ["pair", true],
    ["ai", true],
  ]);
  const listed = (query?: string) => f.admin("GET", `/events/${eventId}`, {}, query);
  expect((await listed()).body.divisions).toEqual(divisions);
  expect(JSON.stringify((await listed()).body)).not.toContain(agentKeyOf(teams[1] ?? {}));
  expect((await listed("withTeamLoginKeys=true")).body.teams).toMatchObject([
    { division: "human" },
    { division: "pair", agentKey: agentKeyOf(teams[1] ?? {}) },
    { division: "ai", agentKey: agentKeyOf(teams[2] ?? {}) },
  ]);
});

test("the credential decides who is calling, and no request field can change it", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  await f.start(eventId);
  const ai = team("ai");
  const token = await signIn(f.service, ai.teamLoginKey);
  const spoofed = {
    ...apiRequest({
      method: "POST",
      path: ENDPOINT,
      token,
      body: { url: OWN_SERVER.frontend, actor: "agent", client: "mcp", division: "pair" },
      query: new URLSearchParams("actor=agent"),
    }),
    actor: "agent",
  };
  await expect(f.service.participant(spoofed)).rejects.toMatchObject({
    status: 403,
    kind: "division_read_only",
  });
  // The gate sits in the authentication the VPN admission check calls as well.
  expect(() => f.service.authenticateParticipant(spoofed)).toThrow(HostError);
  // Like the login key, the agent key itself is a bearer for the exchange only.
  await expect(
    f.service.participant(apiRequest({ method: "GET", path: "/portal/me", token: agentKeyOf(ai) })),
  ).rejects.toMatchObject({ status: 401 });
  for (const [slug, key, actor] of [
    ["human", team("human").teamLoginKey, "human"],
    ["pair", team("pair").teamLoginKey, "human"],
    ["pair", agentKeyOf(team("pair")), "agent"],
    ["ai", ai.teamLoginKey, "human"],
    ["ai", agentKeyOf(ai), "agent"],
  ] as const) {
    const view = await f.portal(key, "GET", "/portal/me");
    expect(view.body.division).toMatchObject({ division: slug, actor });
    expect(view.body.team).toMatchObject({ teamId: team(slug).teamId });
  }
});

test("people of the AI division reach the listed reads and nothing else, whatever the phase", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const ai = team("ai");
  const jobId = f.store.jobs(eventId, ai.teamId)[0]?.jobId ?? "";
  const paths = [...dispatchedPaths(), "/portal/me/added-later", "/portal/me/problems"];
  for (const path of [...READABLE, INSTRUCTION, "/portal/me/cli-credentials"])
    expect(paths).toContain(path);
  expect(paths.length).toBeGreaterThan(25);
  const token = await signIn(f.service, ai.teamLoginKey);
  const call = async (method: string, path: string) => {
    const request = apiRequest({
      method,
      path,
      token,
      body: {},
      query: new URLSearchParams(path.endsWith("deploy-logs") ? { jobId } : {}),
    });
    try {
      return (await f.service.participant(request)).status;
    } catch (error) {
      if (error instanceof HostError) return error.kind;
      throw error;
    }
  };
  const requests = paths.flatMap((path) =>
    ["GET", "POST", "PUT", "PATCH", "DELETE"].map((method) => [method, path] as const),
  );
  const expected = requests
    .filter(([method, path]) => method !== "POST" || path !== INSTRUCTION)
    .map(([method, path]) => [
      method,
      path,
      method === "GET" && READABLE.includes(path) ? 200 : "division_read_only",
    ]);
  for (const enter of [
    async () => undefined,
    async () => f.start(eventId),
    async () => f.admin("POST", `/events/${eventId}/end`),
  ]) {
    await enter();
    const answers: unknown[] = [];
    for (const [method, path] of expected)
      answers.push([method, path, await call(String(method), String(path))]);
    expect(answers).toEqual(expected);
  }
  // Renaming is refused too: the agent reads the team name, so it would be a second instruction.
  expect(f.store.team(ai.teamId).displayName).toBe("ai");
});

test("a read-only view carries no stack output, and the AI agent operates only during play", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const ai = team("ai");
  const agent = agentKeyOf(ai);
  const operations = async () => [
    refusal(await f.portal(agent, "POST", ENDPOINT, { url: OWN_SERVER.frontend })),
    refusal(await f.portal(agent, "PATCH", "/portal/me", { teamName: "renamed" })),
  ];
  const outputs = async (key: string) =>
    ((await f.portal(key, "GET", "/portal/me")).body.problems as { stackOutputs: object }[])[0]
      ?.stackOutputs;
  expect(await operations()).toEqual([
    [409, "scoring_not_started"],
    [409, "scoring_not_started"],
  ]);
  await f.start(eventId);
  expect(await outputs(ai.teamLoginKey)).toEqual({});
  expect(await outputs(agent)).toMatchObject({ Ec2HostHint: expect.any(String) });
  expect((await f.portal(agent, "POST", ENDPOINT, { url: OWN_SERVER.frontend })).status).toBe(200);
  await f.admin("POST", `/events/${eventId}/lock-scoring`);
  expect(await operations()).toEqual([
    [409, "scoring_locked"],
    [409, "scoring_locked"],
  ]);
  await f.admin("DELETE", `/events/${eventId}/lock-scoring`);
  await f.admin("POST", `/events/${eventId}/end`);
  expect(await operations()).toEqual([
    [409, "scoring_ended"],
    [409, "scoring_ended"],
  ]);
  expect((await f.portal(agent, "GET", "/portal/me")).status).toBe(200);
});

test("human and pair teams operate as participants always did", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  await f.start(eventId);
  for (const [slug, key] of [
    ["human", team("human").teamLoginKey],
    ["pair", team("pair").teamLoginKey],
    ["pair", agentKeyOf(team("pair"))],
    ["ai", agentKeyOf(team("ai"))],
  ] as const) {
    const jobId = f.store.jobs(eventId, team(slug).teamId)[0]?.jobId ?? "";
    const issued = await f.portal(
      key,
      "GET",
      "/portal/me/cli-credentials",
      undefined,
      `jobId=${jobId}`,
    );
    expect(issued.status).toBe(200);
    await f.register(key);
    expect((await f.portal(key, "PATCH", "/portal/me", { teamName: `${slug} new` })).status).toBe(
      200,
    );
    // Only the AI division has an instruction.
    if (slug !== "ai")
      expect((await f.portal(key, "POST", INSTRUCTION, { text: "help" })).status).toBe(404);
  }
});

test("an MCP client is refused with a person's key only where divisions apply", async () => {
  const f = await host();
  const { team } = await f.prepared();
  const exchange = (key: string) =>
    f.service.participant(
      apiRequest({ method: "POST", path: "/portal/session", token: key, body: { client: "mcp" } }),
    );
  for (const slug of ["human", "pair", "ai"])
    await expect(exchange(team(slug).teamLoginKey)).rejects.toMatchObject({
      status: 403,
      kind: "agent_key_required",
    });
  expect((await exchange(agentKeyOf(team("pair")))).status).toBe(200);
  const plain = await f.create([{ internalSlug: "plain" }], {});
  const [ordinary] = plain.body.teams as { teamLoginKey: string }[];
  expect((await exchange(ordinary?.teamLoginKey ?? "")).status).toBe(200);
});

test("the one instruction is accepted exactly once, before the start, and survives a restart", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared({ ai: "ai", late: "ai" });
  const ai = team("ai");
  const send = (key: string, text: unknown) => f.portal(key, "POST", INSTRUCTION, { text });
  const division = async (key: string) =>
    (await f.portal(key, "GET", "/portal/me/division")).body as unknown as TeamDivisionView;
  for (const text of ["", "  \n ", 5, "nul\0", "x".repeat(DIVISION_INSTRUCTION_MAX_LENGTH + 1)])
    expect(refusal(await send(ai.teamLoginKey, text))).toEqual([400, "invalid_instruction"]);
  expect((await division(ai.teamLoginKey)).instruction).toEqual({ open: true });

  const results = await Promise.all([
    send(ai.teamLoginKey, "first\nline two"),
    send(ai.teamLoginKey, "second"),
  ]);
  expect(results.map((result) => result.status).sort((a, b) => a - b)).toEqual([201, 409]);
  const accepted = results[0]?.status === 201 ? "first\nline two" : "second";
  f.reopen();
  expect(refusal(await send(ai.teamLoginKey, "third"))).toEqual([409, "instruction_already_sent"]);
  expect((await division(ai.teamLoginKey)).instruction).toMatchObject({
    text: accepted,
    open: false,
  });
  // Until the start, the agent learns only that an instruction exists.
  const waiting = (await division(agentKeyOf(ai))).instruction;
  expect(waiting).toEqual({ sentAt: expect.any(String), open: false });
  expect(refusal(await send(agentKeyOf(team("late")), "from the agent"))).toEqual([
    409,
    "scoring_not_started",
  ]);

  await f.start(eventId, { startsAt: new Date(f.clock.now + 60_000).toISOString() });
  expect((await division(team("late").teamLoginKey)).instruction?.open).toBe(true);
  f.clock.now += 60_000;
  expect(refusal(await send(team("late").teamLoginKey, "too late"))).toEqual([
    409,
    "instruction_closed",
  ]);
  expect(refusal(await send(agentKeyOf(team("late")), "from the agent"))).toEqual([
    403,
    "division_forbidden",
  ]);
  expect((await division(team("late").teamLoginKey)).instruction).toEqual({ open: false });
  expect((await division(agentKeyOf(ai))).instruction?.text).toBe(accepted);
  const listed = (await f.admin("GET", `/events/${eventId}`)).body.teams;
  expect(listed).toMatchObject([{ instructionSentAt: expect.any(String) }, {}]);
  expect(JSON.stringify(listed)).not.toContain(accepted);
});

test("rotating a team's keys revokes both of them and their sign-ins at once", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const pair = team("pair");
  const tokens = await Promise.all(
    [pair.teamLoginKey, agentKeyOf(pair)].map((key) => signIn(f.service, key)),
  );
  const rotated = await f.admin("POST", `/events/${eventId}/teams/${pair.teamId}/rotate-login-key`);
  expect(rotated.status).toBe(200);
  for (const token of tokens)
    await expect(
      f.service.participant(apiRequest({ method: "GET", path: "/portal/me", token })),
    ).rejects.toMatchObject({ status: 401 });
  for (const key of [pair.teamLoginKey, agentKeyOf(pair)])
    await expect(signIn(f.service, key)).rejects.toMatchObject({ status: 401 });
  const actor = async (key: unknown) =>
    ((await f.portal(String(key), "GET", "/portal/me/division")).body as { actor?: string }).actor;
  expect(await actor(rotated.body.teamLoginKey)).toBe("human");
  expect(await actor(rotated.body.agentKey)).toBe("agent");
  expect(await actor(agentKeyOf(team("ai")))).toBe("agent");
  const human = await f.admin(
    "POST",
    `/events/${eventId}/teams/${team("human").teamId}/rotate-login-key`,
  );
  expect(human.body.agentKey).toBeUndefined();
});

test("the host judges a full stop, a short recovery, a gap and a lasting recovery differently", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const { teamId, teamLoginKey } = team("human");
  await f.start(eventId);
  const verdict = async () => (await f.judgement(eventId, teamId)).verdict;
  expect(await verdict()).toBe("insufficient");
  expect(
    refusal(
      await f.portal(teamLoginKey, "POST", ENDPOINT, {
        url: "http://ec2-203-0-113-99.example.com",
      }),
    ),
  ).toEqual([422, "not_own_server"]);
  expect(refusal(await f.portal(teamLoginKey, "POST", ENDPOINT, { url: OWN_SERVER.api }))).toEqual([
    422,
    "not_own_server",
  ]);
  await f.register(teamLoginKey);
  f.stopped.add(`${teamId}:frontend`).add(`${teamId}:api`);
  // A server that never answered yet is not observed, exactly as for scoring.
  await f.observe(1);
  expect(await verdict()).toBe("insufficient");
  f.stopped.clear();
  await f.observe(2);
  f.stopped.add(`${teamId}:frontend`).add(`${teamId}:api`);
  await f.observe(6);
  expect(await verdict()).toBe("down");
  f.stopped.clear();
  await f.observe(1);
  expect(await verdict()).toBe("unstable");
  await f.observe(3);
  expect(await verdict()).toBe("unstable");
  f.skip(1);
  expect(await verdict()).toBe("insufficient");
  await f.observe(4);
  expect(await verdict()).toBe("insufficient");
  await f.observe(1);
  const judged = await f.judgement(eventId, teamId);
  expect(judged).toMatchObject({ verdict: "recovered", healthyMinutes: 5, requiredMinutes: 5 });

  // The same rows, read by a restarted host, and the evidence alone both replay to this verdict.
  f.reopen();
  expect(await f.judgement(eventId, teamId)).toEqual(judged);
  expect(
    judgeRecovery({
      problemId: BATTLE,
      services: ["frontend", "api"],
      minutes: judged,
      observations: judged.observations,
    }),
  ).toEqual(judged);
  // Participants get the verdict without the host's records of it.
  const own = (await f.portal(teamLoginKey, "GET", "/portal/me")).body.division;
  expect(own).toMatchObject({
    recovery: [{ problemId: BATTLE, verdict: "recovered", healthyMinutes: 5, requiredMinutes: 5 }],
  });
  expect(JSON.stringify(own)).not.toContain("generation");
  // Another team's recovery is not this team's.
  expect((await f.judgement(eventId, team("pair").teamId)).verdict).toBe("insufficient");
});

test("a redeploy breaks the run, and the previous server is no longer observed", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const { teamId, teamLoginKey } = team("human");
  await f.start(eventId);
  await f.register(teamLoginKey);
  await f.observe(7);
  expect((await f.judgement(eventId, teamId)).verdict).toBe("recovered");
  const [job] = f.store.jobs(eventId, teamId);
  if (!job) throw new Error("Missing fixture job");
  f.store.putJob({ ...job, deployedAt: f.clock.now });
  await f.observe(2);
  expect(await f.judgement(eventId, teamId)).toMatchObject({
    verdict: "unstable",
    healthyMinutes: 2,
  });
  const unit = unitOf(job);
  f.store.putJob({
    ...job,
    deployedAt: f.clock.now,
    unit: JSON.stringify({
      ...unit,
      outputs: { ...unit.outputs, Ec2HostHint: "ec2-203-0-113-77.example.com" },
    }),
  });
  const scored = f.store.team(teamId).scoreEvents.length;
  await f.observe(2);
  expect((await f.judgement(eventId, teamId)).verdict).toBe("insufficient");
  expect(f.store.team(teamId).scoreEvents).toHaveLength(scored);
});

test("the end keeps the final verdict, also when a teardown is what ended the event", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared();
  const { teamId, teamLoginKey } = team("human");
  await f.start(eventId, { startNow: true, durationMinutes: 60 });
  await f.register(teamLoginKey);
  await f.observe(7);
  const judged = await f.judgement(eventId, teamId);
  expect(judged.verdict).toBe("recovered");
  expect((await f.admin("DELETE", `/events/${eventId}`)).status).toBe(202);
  await f.service.drain();
  f.skip(90);
  expect(await f.judgement(eventId, teamId)).toEqual(judged);
});

test("each division has its own ranking and timeline, also while the board is frozen", async () => {
  const f = await host();
  const { eventId, team } = await f.prepared({
    "human-a": "human",
    "human-b": "human",
    pair: "pair",
    ai: "ai",
  });
  await f.start(eventId, { startNow: true, durationMinutes: 20 });
  await f.register(agentKeyOf(team("pair")));
  await f.observe(3);
  await f.register(team("human-b").teamLoginKey);
  await f.observe(2);
  const board = async (key: string) => {
    const body = (await f.portal(key, "GET", "/portal/leaderboard")).body;
    return body as unknown as LeaderboardResponse;
  };
  const rows = (entries: LeaderboardResponse["entries"]) =>
    entries.map((entry) => [entry.rank, entry.teamName, entry.score, entry.isMyTeam]);
  const own = await board(team("human-a").teamLoginKey);
  expect(own.division).toBe("human");
  expect(rows(own.entries)).toEqual([
    [1, "human-b", 200, false],
    [2, "human-a", 0, true],
  ]);
  expect(own.otherDivisions?.map((group) => [group.division, rows(group.entries)])).toEqual([
    ["pair", [[1, "pair", 500, false]]],
    ["ai", [[1, "ai", 0, false]]],
  ]);
  const timeline = (
    await f.portal(team("pair").teamLoginKey, "GET", "/portal/leaderboard/score-events")
  ).body as unknown as {
    division: string;
    teams: { teamName: string }[];
    otherDivisions: { division: string; teams: { teamName: string; events: object[] }[] }[];
  };
  expect(timeline.teams.map((entry) => entry.teamName)).toEqual(["pair"]);
  expect(
    timeline.otherDivisions.map((group) => [
      group.division,
      group.teams.map((entry) => [entry.teamName, entry.events.length]),
    ]),
  ).toEqual([
    [
      "human",
      [
        ["human-b", 2],
        ["human-a", 0],
      ],
    ],
    ["ai", [["ai", 0]]],
  ]);
  await f.start(eventId, { scoreboardFreezeMinutes: 17 });
  const frozen = await board(team("human-a").teamLoginKey);
  expect(frozen.scoreboardFrozen).toBe(true);
  expect(rows(frozen.entries).map((row) => row[2])).toEqual([0, 0]);
  expect(rows(frozen.otherDivisions?.[0]?.entries ?? []).map((row) => row[2])).toEqual([300]);
});

test("a database from before divisions opens unchanged and its events have none", async () => {
  const f = await host();
  const created = await f.create([{ internalSlug: "old" }], {});
  const eventId = String(created.body.eventId);
  const [old] = created.body.teams as { teamId: string; teamLoginKey: string }[];
  if (!old) throw new Error("Missing fixture team");
  f.store.database.exec("DROP TABLE host_agent_keys; DROP TABLE host_division_instructions;");
  f.reopen();
  const view = await f.portal(old.teamLoginKey, "GET", "/portal/me");
  expect(view.status).toBe(200);
  expect("division" in view.body).toBe(false);
  expect((await f.portal(old.teamLoginKey, "GET", "/portal/me/division")).status).toBe(404);
  const board = await f.portal(old.teamLoginKey, "GET", "/portal/leaderboard");
  expect(Object.keys(board.body)).toEqual(["eventId", "scoreboardFrozen", "entries"]);
  const detail = await f.admin("GET", `/events/${eventId}`, {}, "withTeamLoginKeys=true");
  expect((detail.body.teams as object[]).map((entry) => Object.keys(entry))).toEqual([
    ["teamId", "internalSlug", "displayName", "awsAccountId", "teamLoginKey"],
  ]);
});
