import { Database } from "bun:sqlite";
import { afterEach, expect, test } from "bun:test";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import Ajv from "ajv";
import schema from "../../problem-pack/catalog-schema.json";
import { ApplicationEngine } from "../application-runtime/engine";
import { judge } from "../application-runtime/judge";
import { applicationEnvironment } from "../application-runtime/process";
import { cdkProjects, startCommand } from "../application-runtime/source";
import { randomToken } from "../auth";
import { CompetitionEngine } from "../competition-engine";
import type { Problem } from "../model";
import { parseOptions } from "../options";
import { HostingService } from "../service";
import { HostStore } from "../store";
import { type ApplicationFixture, applicationFixture } from "./application-fixture";
import { asTeam } from "./participant-session";

const TIMING = { pollMs: 50, settleMs: 600, watchMs: 50 };
const closing: (() => Promise<void> | void)[] = [];
// The host refuses to talk to a simulator from a process that has a proxy, and this simulator is
// on loopback.
for (const name of ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"])
  for (const spelling of [name, name.toLowerCase()]) process.env[spelling] = "";
afterEach(async () => {
  for (const close of closing.splice(0).reverse()) await close();
});

function application(stacks = 12): ApplicationFixture {
  const fixture = applicationFixture(stacks);
  closing.push(() => fixture.close());
  return fixture;
}

/** A host that serves only the application, with its organizer signed in. */
function host(fixture: ApplicationFixture, path = fixture.application) {
  const log: string[] = [];
  const applications = new ApplicationEngine({
    dataDirectory: fixture.data,
    paths: [path],
    simulatorBinary: fixture.simulator,
    log: (line) => log.push(line),
    timing: TIMING,
  });
  const engine = new CompetitionEngine(
    fileURLToPath(new URL("../../../", import.meta.url)),
    fixture.data,
    false,
    undefined,
    undefined,
    undefined,
    false,
    [],
    applications,
  );
  const store = new HostStore(new Database(join(fixture.data, "host.db")));
  const service = new HostingService(store, engine, randomToken(), Date.now, (line) =>
    log.push(line),
  );
  const token = randomToken();
  const { key } = store.ensureLocalOrganizerKey();
  const secret = key ?? store.rotateLocalOrganizerKey();
  store.addSession(
    token,
    randomToken(),
    Date.now() + 60_000,
    Date.now(),
    store.verifyLocalOrganizerKey(secret),
  );
  const admin = async (method: string, address: string, body?: unknown) =>
    service.admin({ method, path: address, body, token, query: new URLSearchParams() });
  return { log, applications, store, service, admin, problems: applications.catalog() };
}

function requiredProblem(problems: readonly Problem[]): Problem {
  const [problem] = problems;
  if (!problem) throw new Error("The application became no problem.");
  return problem;
}

/** Creates, prepares and starts an event with one team, and returns how the team sees it. */
async function startedEvent({ admin, service, problems, store }: ReturnType<typeof host>) {
  const { problemId } = requiredProblem(problems);
  const created = await admin("POST", "/events", {
    name: "Order desk day",
    teams: [{ internalSlug: "alpha" }],
    problems: [{ problemId }],
  });
  expect(created.status).toBe(201);
  const { eventId, teams } = created.body as {
    eventId: string;
    teams: { teamLoginKey: string }[];
  };
  await admin("POST", `/events/${eventId}/deploy`, {});
  await service.drain();
  const token = teams[0]?.teamLoginKey ?? "";
  const team = (method: string, path: string, body?: unknown) =>
    asTeam(service, { method, path, body, token, query: new URLSearchParams() });
  return { eventId, problemId, team, job: () => store.jobs(eventId)[0] };
}

interface TeamView {
  problems: {
    status: string;
    score: number;
    provider: string;
    stackOutputs: Record<string, string>;
    deployLog: { entries: { message: string }[] };
  }[];
}

test("an application folder becomes a scored problem, with every stack and no change to the folder", async () => {
  const fixture = application(12);
  expect(startCommand(fixture.application)).toEqual({
    command: ["make", "local"],
    file: "Makefile",
  });
  expect(cdkProjects(fixture.application)).toEqual(["infrastructure/cdk.json"]);
  const running = host(fixture);
  closing.push(() => running.service.stopLocalEnvironments().then(() => running.store.close()));

  const { eventId, problemId, team, job } = await startedEvent(running);
  expect(problemId).toBe("order-desk");
  expect(job()).toMatchObject({ status: "COMPLETE" });
  expect(
    (await running.admin("PATCH", `/events/${eventId}/schedule`, { startNow: true })).status,
  ).toBe(200);

  const view = async () => ((await team("GET", "/portal/me")).body as TeamView).problems[0];
  const before = await view();
  expect(before).toMatchObject({ status: "COMPLETE", provider: "local", score: 0 });
  // The simulator's own browser command: nobody has to look for an address.
  expect(Object.values(before?.stackOutputs ?? {})).toEqual([
    join(fixture.application, "run", "sdk", "open-browser"),
  ]);
  expect(before?.deployLog.entries).toHaveLength(12);

  const answer = (flag: string) =>
    team("POST", "/portal/me/submit-flag", { problemId, flag }).then(({ body }) => body);
  expect(await answer("desk-part-99")).toMatchObject({ kind: "wrong" });
  // The answer is data for the check, never a shell command.
  expect(await answer("$(touch owned)")).toMatchObject({ kind: "wrong" });
  expect(await answer("desk-part-12")).toMatchObject({ kind: "ok", totalScore: 100 });
  expect(await view()).toMatchObject({ score: 100 });
  expect(existsSync(join(fixture.data, "applications", "order-desk", "owned"))).toBe(false);

  expect(
    (await running.admin("DELETE", `/events/${eventId}/deployments/${job()?.jobId}`, {})).status,
  ).toBe(202);
  await running.service.drain();
  expect(job()).toMatchObject({ status: "DELETED", unit: null });
  expect(readFileSync(join(fixture.application, "ended.log"), "utf8")).toBe("stopped\n");
});

test("a host that restarts finds the running application, and its shutdown ends it", async () => {
  const fixture = application(1);
  const first = host(fixture);
  const { job } = await startedEvent(first);
  first.store.close();

  const second = host(fixture);
  closing.push(() => second.store.close());
  await second.service.recover();
  expect(second.store.jobs()[0]).toMatchObject({ status: "COMPLETE" });
  expect(await second.service.stopLocalEnvironments()).toEqual({ stopped: 1, failed: 0, cloud: 0 });
  expect(second.store.jobs()[0]).toMatchObject({ status: "DELETED", unit: null });
  expect(readFileSync(join(fixture.application, "ended.log"), "utf8")).toBe("stopped\n");
  expect(job).toBeFunction();
});

test("a failed start says why, leaves nothing running and can be repeated", async () => {
  const fixture = application(1);
  host(fixture).store.close();
  const settings = join(fixture.data, "applications", "order-desk", "application.json");
  const draft = JSON.parse(readFileSync(settings, "utf8"));
  const environment = { FAIL: "1", COMPOSE_PROJECT_NAME: "{name}-own" };
  writeFileSync(settings, JSON.stringify({ ...draft, environment }));

  const running = host(fixture);
  closing.push(() => running.store.close());
  const { eventId, job } = await startedEvent(running);
  for (const attempt of [1, 2]) {
    expect(job()).toMatchObject({ status: "FAILED", unit: null });
    expect(job()?.error).toContain('"make local" ended with exit code 2');
    if (attempt === 2) break;
    await running.admin("POST", `/events/${eventId}/deploy`, {});
    await running.service.drain();
  }
  const [output] = [...new Bun.Glob("application-runs/*/output.log").scanSync(fixture.data)];
  const text = readFileSync(join(fixture.data, output ?? ""), "utf8");
  expect(text).toMatch(/Starting as tenka-[0-9a-f]{8}-1-own/u);
  expect(text).toContain("The database image is missing");
});

test("one more environment than the application allows is refused before anything starts", async () => {
  const fixture = application(1);
  const running = host(fixture);
  closing.push(() => running.store.close());
  const { problemId } = requiredProblem(running.problems);
  await expect(
    running.admin("POST", "/events", {
      name: "Too many",
      teams: [{ internalSlug: "alpha" }, { internalSlug: "beta" }],
      problems: [{ problemId }],
    }),
  ).rejects.toThrow("at most 1 time(s) at once");
});

test("the draft follows the catalog schema and stays as the organizer edited it", () => {
  const fixture = application(1);
  const first = host(fixture);
  first.store.close();
  const directory = join(fixture.data, "applications", "order-desk");
  const metadata = JSON.parse(readFileSync(join(directory, "metadata.json"), "utf8"));
  const validate = new Ajv({ strict: false, allErrors: true, validateFormats: false }).compile(
    schema,
  );
  expect(validate(metadata), JSON.stringify(validate.errors)).toBe(true);

  writeFileSync(
    join(directory, "metadata.json"),
    JSON.stringify({ ...metadata, name: "Find the address" }),
  );
  const settings = join(directory, "application.json");
  const drafted = JSON.parse(readFileSync(settings, "utf8"));
  const checks = { answer: { output: "desk-part-1.Address" } };
  writeFileSync(settings, JSON.stringify({ ...drafted, checks }));
  const second = host(fixture);
  second.store.close();
  expect(requiredProblem(second.problems)).toMatchObject({
    name: "Find the address",
    runtime: "application",
  });

  writeFileSync(settings, JSON.stringify({ ...drafted, checks: {} }));
  expect(() => host(fixture)).toThrow(/missing: answer/u);
});

test("a check that fails costs nothing and tells participants no detail", async () => {
  const context = { problemDirectory: "/", checkId: "answer", teamId: "alpha", stacks: [] };
  const shell = (script: string, limit?: number) =>
    judge({ command: ["/bin/sh", "-c", script] }, "guess", context, limit);
  expect(await shell("cat; exit 1")).toEqual({ correct: false, message: "guess" });
  await expect(shell("echo /private/path >&2; exit 7")).rejects.toThrow(
    "The answer check failed. Nothing was scored; ask the organizer.",
  );
  await expect(shell("sleep 5", 50)).rejects.toThrow("took too long");
  await expect(judge({ output: "main.Url" }, "guess", context)).rejects.toThrow(
    "no stack output main.Url",
  );
});

test("real AWS credentials and the host's own settings stay out of the application", () => {
  const environment = applicationEnvironment(
    {
      PATH: "/bin",
      AWS_PROFILE: "production",
      AWS_SECRET_ACCESS_KEY: "synthetic",
      TENKACLOUD_KEY: "synthetic",
      MAKEFLAGS: "-j4",
      LOCAL_ARGS: "--application x",
    },
    { DESK_PORT: "8080" },
  );
  expect(environment).toEqual({
    PATH: "/bin",
    AWS_CONFIG_FILE: "/dev/null",
    AWS_SHARED_CREDENTIALS_FILE: "/dev/null",
    AWS_EC2_METADATA_DISABLED: "true",
    DESK_PORT: "8080",
  });
});

test("only same-machine hosting accepts an application", () => {
  expect(
    parseOptions(["--application", "desk", "--application", "shop"], "/repository", {}),
  ).toMatchObject({
    applicationPaths: [join(process.cwd(), "desk"), join(process.cwd(), "shop")],
  });
  for (const exposed of [
    // eslint-disable-next-line sonarjs/no-hardcoded-ip -- synthetic CLI configuration; no connection
    ["--lan", "192.168.1.2", "--unsafe-lan"],
    [
      "--behind-proxy",
      "--public-admin-origin",
      "https://a.example",
      "--public-participant-origin",
      "https://b.example",
    ],
  ])
    expect(() => parseOptions(["--application", "desk", ...exposed], "/repository", {})).toThrow(
      "same-machine hosting only",
    );
});
