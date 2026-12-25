import { Database } from "bun:sqlite";
import { afterEach, expect, test } from "bun:test";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer, type IncomingHttpHeaders, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { apiRequest, HOST_KEY, loginAdmin } from "../bench/state-setup";
import { CloudFormationEngine } from "../cloudformation-engine";
import { CompetitionEngine } from "../competition-engine";
import { SurfaceGateways } from "../gateways";
import { closeServer, listen } from "../http";
import { HostingService } from "../service";
import { SIMULATOR_ACCOUNT, SIMULATOR_DEPLOY_ROLE } from "../simulator-bootstrap";
import { connectSimulatorWeb, stageAddress } from "../simulator-web";
import { HostStore } from "../store";
import { FakeAws, noSsm, OPERATOR_ACCOUNT } from "./fake-aws";
import { asTeam } from "./participant-session";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const OPERATOR_TOKEN = "operator-token-that-no-browser-may-see-0123456789";
const STAGE = "/_simulator/providers/aws/_execute-api/ap-northeast-1/0123456789/play/";
const PAGE = "<!doctype html><title>Reception</title>";
const cleanup: (() => void | Promise<void>)[] = [];
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close();
});

interface Seen {
  method: string;
  url: string;
  headers: IncomingHttpHeaders;
  body: string;
}

/** Answers like the Simulator: every API response is a download behind the operator token. */
async function simulator() {
  const seen: Seen[] = [];
  const state = { status: 200 };
  const server = createServer((incoming, response) => {
    let body = "";
    incoming.on("data", (chunk) => {
      body += String(chunk);
    });
    incoming.on("end", () => {
      const { method = "", url = "", headers } = incoming;
      seen.push({ method, url, headers, body });
      const allowed = headers["x-simulator-token"] === OPERATOR_TOKEN && url.startsWith(STAGE);
      response.writeHead(allowed ? state.status : 401, {
        "content-type": "application/octet-stream",
        "content-disposition": "attachment",
        "content-security-policy": "sandbox; default-src 'none'",
      });
      response.end(method === "GET" ? PAGE : JSON.stringify({ received: body }));
    });
  });
  const endpoint = await listen(server, "127.0.0.1", 0);
  cleanup.push(() => closeServer(server));
  return { endpoint, seen, state };
}

async function event(problemId = "kintone-aruaru") {
  const directory = mkdtempSync(join(tmpdir(), "tenka-stack-page-"));
  cleanup.push(() => rmSync(directory, { recursive: true, force: true }));
  const upstream = await simulator();
  const store = new HostStore(new Database(":memory:"));
  cleanup.push(() => store.close());
  const aws = new FakeAws();
  const cloud = new CloudFormationEngine(root, {
    simulatorEndpoint: upstream.endpoint,
    simulatorWeb: connectSimulatorWeb(upstream.endpoint, OPERATOR_TOKEN, () => undefined),
    ssm: noSsm,
    region: "ap-northeast-1",
    externalId: "fixture-external-id-0123456789",
    operatorAccountId: async () => OPERATOR_ACCOUNT,
    sts: aws.sts as never,
    cloudFormation: aws.cloudFormation as never,
    team: (job) => store.team(job.teamId),
    sleep: async () => undefined,
    pollIntervalMs: 0,
    timeoutMs: 1000,
  });
  const engine = new CompetitionEngine(root, directory, false, cloud);
  const service = new HostingService(store, engine, HOST_KEY);
  service.accountConnection = {
    region: "ap-northeast-1",
    operatorAccountId: OPERATOR_ACCOUNT,
    externalId: "fixture-external-id-0123456789",
    verify: async () => undefined,
  };
  // Port 0 for every slot: the operating system picks free ports.
  const gateways = new SurfaceGateways("127.0.0.1", service, { start: 0, end: 0 });
  cleanup.push(() => gateways.close());
  service.surfaceLink = (job, team, path) => gateways.link(job, team, path);
  service.closeSurface = (jobId) => gateways.closeJob(jobId);
  const token = await loginAdmin(service);
  const admin = (method: string, path: string, body: Record<string, unknown> = {}) =>
    service.admin(apiRequest({ method, path, token, body }));
  await admin("POST", "/admin/competitor-accounts", {
    awsAccountId: SIMULATOR_ACCOUNT,
    competitorRoleName: SIMULATOR_DEPLOY_ROLE,
  });
  await admin("POST", `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}/verify`);
  const created = await admin("POST", "/events", {
    name: "Booth",
    teams: [{ internalSlug: "alpha", awsAccountId: SIMULATOR_ACCOUNT }],
    problems: [{ problemId }],
  });
  const { eventId } = created.body as { eventId: string };
  const deploy = async () => {
    await admin("POST", `/events/${eventId}/deploy`);
    await service.drain();
  };
  const start = () => admin("PATCH", `/events/${eventId}/schedule`, { startNow: true });
  const view = async () => {
    const team = store.teams(eventId)[0];
    if (!team) throw new Error("Missing team");
    const response = await asTeam(
      service,
      apiRequest({ method: "GET", path: "/portal/me", token: team.loginKey }),
    );
    const problem = (response.body as { problems: Record<string, unknown>[] }).problems[0];
    if (!problem) throw new Error("Missing problem");
    return problem as { stackOutputs: Record<string, string>; accessError?: string };
  };
  return { ...upstream, admin, aws, deploy, engine, eventId, service, start, store, view };
}

/** A raw request, so a path reaches the gateway exactly as written. */
function send(
  origin: string,
  method: string,
  path: string,
  headers: Record<string, string>,
  body?: string,
): Promise<{ status: number; headers: IncomingHttpHeaders; body: string }> {
  const { hostname, port } = new URL(origin);
  return new Promise((resolve, reject) => {
    const outgoing = request({ hostname, port, method, path, headers }, (response) => {
      let text = "";
      response.on("data", (chunk) => {
        text += String(chunk);
      });
      response.on("end", () =>
        resolve({ status: response.statusCode ?? 0, headers: response.headers, body: text }),
      );
    });
    outgoing.on("error", reject);
    outgoing.end(body);
  });
}

async function open(link: string) {
  const { origin } = new URL(link);
  const joined = await send(origin, "GET", link.slice(origin.length), {});
  const cookie = joined.headers["set-cookie"]?.[0]?.split(";")[0] ?? "";
  return { origin, cookie, location: joined.headers.location };
}

test("a team opens its own stack's page through the exercise gateway, and nothing else on the Simulator", async () => {
  const fixture = await event();
  await fixture.deploy();
  const job = fixture.store.jobs(fixture.eventId)[0];
  expect(job).toMatchObject({ status: "COMPLETE", offset: 1000 });
  // The environment was ready only after its page answered.
  expect(fixture.seen).toMatchObject([{ method: "GET", url: STAGE }]);
  expect((await fixture.view()).stackOutputs).toEqual({});

  await fixture.start();
  const problem = await fixture.view();
  // The address only real AWS answers and the flag are both withheld.
  expect(JSON.stringify(problem)).not.toContain("amazonaws.com");
  expect(JSON.stringify(problem)).not.toContain("TC{tc-kintone-aruaru");
  const link = problem.stackOutputs.PlayUrl ?? "";
  const { origin, cookie, location } = await open(link);
  expect(location).toBe("/play/");

  const page = await send(origin, "GET", "/play/", {
    cookie,
    "x-simulator-principal": "someone",
    "x-simulator-service": "s3",
    "x-amz-target": "Other.Operation",
    authorization: "Bearer participant-value",
  });
  expect(page).toMatchObject({ status: 200, body: PAGE });
  expect(page.headers["content-type"]).toBe("text/html; charset=utf-8");
  expect(page.headers["content-disposition"]).toBeUndefined();
  expect(JSON.stringify(page)).not.toContain(OPERATOR_TOKEN);
  const relayed = fixture.seen.at(-1)?.headers ?? {};
  expect(Object.keys(relayed).filter((name) => /^(x-|authorization|cookie)/u.test(name))).toEqual([
    "x-simulator-token",
  ]);

  const answer = await send(
    origin,
    "POST",
    "/play/?team=1",
    { cookie, origin, "content-type": "application/json" },
    '{"do":"start"}',
  );
  expect(answer.status).toBe(200);
  expect(answer.headers["content-type"]).toBe("application/json; charset=utf-8");
  expect(JSON.parse(answer.body)).toEqual({ received: '{"do":"start"}' });
  expect(fixture.seen.at(-1)).toMatchObject({ method: "POST", url: `${STAGE}?team=1` });

  const before = fixture.seen.length;
  for (const path of [
    "/",
    "/play",
    "/play/other",
    "/_simulator/v1/capabilities",
    "/play/../_simulator/v1/capabilities",
    "/play/%2e%2e/_simulator/v1/capabilities",
    "/play/..%2f..%2f_simulator%2fv1%2fcapabilities",
  ])
    expect((await send(origin, "GET", path, { cookie })).status).toBe(404);
  expect((await send(origin, "GET", "/play/", {})).status).toBe(401);
  expect(
    (await send(origin, "POST", "/play/", { cookie, origin: "http://other.example" }, "{}")).status,
  ).toBe(403);
  expect(fixture.seen).toHaveLength(before);

  await fixture.admin("DELETE", `/events/${fixture.eventId}`);
  await fixture.service.drain();
  expect(fixture.store.jobs(fixture.eventId)[0]?.status).toBe("DELETED");
  await expect(send(origin, "GET", "/play/", { cookie })).rejects.toThrow();
});

test("an environment whose page does not answer is reported as failed, and a retry can recover it", async () => {
  const fixture = await event();
  fixture.state.status = 502;
  await fixture.deploy();
  expect(fixture.store.jobs(fixture.eventId)[0]).toMatchObject({
    status: "FAILED",
    error: expect.stringContaining("its page answered HTTP 502"),
  });
  fixture.state.status = 200;
  await fixture.admin("POST", `/events/${fixture.eventId}/deploy`, { retryFailedOnly: true });
  await fixture.service.drain();
  expect(fixture.store.jobs(fixture.eventId)[0]?.status).toBe("COMPLETE");
  expect(fixture.aws.deleted).toHaveLength(1);
});

test("a stack without a page takes no gateway port and keeps its outputs", async () => {
  const fixture = await event("hello-world");
  await fixture.deploy();
  await fixture.start();
  expect(fixture.store.jobs(fixture.eventId)[0]).toMatchObject({ status: "COMPLETE", offset: 0 });
  expect(fixture.seen).toEqual([]);
  expect(Object.keys((await fixture.view()).stackOutputs)).toEqual(["ParameterName"]);
});

test.each([
  undefined,
  "https://example.com/play/",
  "https://0123456789.execute-api.us-east-1.amazonaws.com/play/",
  "https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/more/",
  "https://0123456789.execute-api.ap-northeast-1.amazonaws.com.example/play/",
  "wss://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/",
])("an output that is not the stack's own stage address is refused (%p)", (output) => {
  expect(() => stageAddress(output, "ap-northeast-1")).toThrow("its own API Gateway stage");
});
