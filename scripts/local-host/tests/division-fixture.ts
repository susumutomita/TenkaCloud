import { Database } from "bun:sqlite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type {
  RecoveryJudgement,
  TeamDivision,
} from "../../../packages/portal-contracts/src/divisions";
import { apiRequest, HOST_KEY, loginAdmin } from "../bench/state-setup";
import { unitOf } from "../cloud-runtime-contract";
import { CloudFormationEngine } from "../cloudformation-engine";
import { CompetitionEngine } from "../competition-engine";
import { HostError } from "../model";
import { HostingService } from "../service";
import { SIMULATOR_ACCOUNT } from "../simulator-bootstrap";
import { HostStore } from "../store";
import { FakeAws, noSsm, SIMULATOR_ENDPOINT } from "./fake-aws";
import { signIn } from "./participant-session";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const EXTERNAL_ID = "host-external-id-0123456789";
export const BATTLE = "hello-world-battle";
const MINUTE_MS = 60_000;

/** The addresses the fake Simulator reports as each team's own server. */
export const OWN_SERVER = {
  frontend: "http://ec2-203-0-113-10.example.com",
  api: "http://ec2-203-0-113-10.example.com:8080",
} as const;

export interface DivisionTeam {
  readonly teamId: string;
  readonly internalSlug: string;
  readonly division?: TeamDivision;
  readonly teamLoginKey: string;
  readonly agentKey?: string;
}

interface Reply {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

/** A local host with the recovery Battle on a file database, a movable clock and fake servers. */
export async function divisionHost() {
  const directory = mkdtempSync(join(tmpdir(), "tenka-divisions-"));
  const databasePath = join(directory, "host.sqlite");
  let store = new HostStore(new Database(databasePath));
  const clock = { now: Date.parse("2026-11-03T00:00:00.000Z") };
  /** Services that do not answer, as `<teamId>:frontend` or `<teamId>:api`. */
  const stopped = new Set<string>();
  const aws = new FakeAws();
  const cloud = new CloudFormationEngine(root, {
    simulatorEndpoint: SIMULATOR_ENDPOINT,
    simulatorBattle: {
      clockDomain: "same-host-clock",
      probe: (job) => async (url) => {
        const slot = new URL(url).port === "8080" ? "api" : "frontend";
        const ok = !stopped.has(`${job.teamId}:${slot}`);
        return { ok, status: ok ? 200 : 503, responseTimeMs: 1 };
      },
      seal: async () => undefined,
    },
    ssm: noSsm,
    region: "ap-northeast-1",
    externalId: EXTERNAL_ID,
    operatorAccountId: async () => "999999999999",
    sts: aws.sts as never,
    cloudFormation: aws.cloudFormation as never,
    team: (job) => store.team(job.teamId),
    sleep: async () => undefined,
    pollIntervalMs: 0,
    timeoutMs: 60_000,
  });
  const engine = new CompetitionEngine(root, directory, false, cloud);
  const open = () => {
    const service = new HostingService(
      store,
      engine,
      HOST_KEY,
      () => clock.now,
      () => undefined,
    );
    service.accountConnection = {
      region: "ap-northeast-1",
      operatorAccountId: "999999999999",
      externalId: EXTERNAL_ID,
      verify: async () => undefined,
    };
    return service;
  };
  let service = open();
  const adminToken = await loginAdmin(service);
  const reply = async (call: Promise<{ status: number; body: unknown }>): Promise<Reply> => {
    try {
      const response = await call;
      return { status: response.status, body: response.body as Record<string, unknown> };
    } catch (error) {
      if (!(error instanceof HostError)) throw error;
      return { status: error.status, body: { kind: error.kind, message: error.message } };
    }
  };
  const admin = (method: string, path: string, body: unknown = {}, query = "") =>
    reply(
      service.admin(
        apiRequest({ method, path, token: adminToken, body, query: new URLSearchParams(query) }),
      ),
    );
  /** A participant request signed in with this key, exactly as a browser or agent sends it. */
  const portal = async (key: string, method: string, path: string, body?: unknown, query = "") => {
    const token = await signIn(service, key);
    return reply(
      service.participant(
        apiRequest({ method, path, token, body, query: new URLSearchParams(query) }),
      ),
    );
  };
  await admin("POST", "/admin/competitor-accounts", { awsAccountId: SIMULATOR_ACCOUNT });
  await admin("POST", `/admin/competitor-accounts/${SIMULATOR_ACCOUNT}/verify`);

  const create = (
    teams: readonly { internalSlug: string; division?: unknown }[],
    extra: Record<string, unknown> = {
      divisions: { agentModel: "shared model", agentBudget: "10 USD" },
    },
    problems: readonly string[] = [BATTLE],
  ) =>
    admin("POST", "/events", {
      name: "recovery",
      teams: teams.map((team) => ({ ...team, awsAccountId: SIMULATOR_ACCOUNT })),
      problems: problems.map((problemId) => ({ problemId })),
      ...extra,
    });

  return {
    directory,
    databasePath,
    clock,
    stopped,
    engine,
    get store() {
      return store;
    },
    get service() {
      return service;
    },
    admin,
    portal,
    create,
    /** Three divisions, deployed and not started. */
    async prepared(
      slugs: Record<string, TeamDivision> = { human: "human", pair: "pair", ai: "ai" },
    ) {
      const created = await create(
        Object.entries(slugs).map(([internalSlug, division]) => ({ internalSlug, division })),
      );
      if (created.status !== 201) throw new Error(JSON.stringify(created));
      const eventId = String(created.body.eventId);
      await admin("POST", `/events/${eventId}/deploy`);
      await service.drain();
      for (const job of store.jobs(eventId)) {
        const unit = unitOf(job);
        store.putJob({
          ...job,
          unit: JSON.stringify({
            ...unit,
            outputs: {
              ...unit.outputs,
              ParticipantViewerRoleArn: `arn:aws:iam::${SIMULATOR_ACCOUNT}:role/tc-viewer`,
            },
          }),
        });
      }
      const teams = created.body.teams as DivisionTeam[];
      const team = (slug: string): DivisionTeam => {
        const found = teams.find((entry) => entry.internalSlug === slug);
        if (!found) throw new Error(`Missing fixture team ${slug}`);
        return found;
      };
      return { eventId, teams, team };
    },
    start: (eventId: string, schedule: Record<string, unknown> = { startNow: true }) =>
      admin("PATCH", `/events/${eventId}/schedule`, schedule),
    register: async (key: string) => {
      for (const [slot, url] of Object.entries(OWN_SERVER)) {
        const registered = await portal(
          key,
          "POST",
          `/portal/me/problems/${BATTLE}/endpoints/${slot}`,
          { url },
        );
        if (registered.status !== 200) throw new Error(JSON.stringify(registered));
      }
    },
    /** Observe this many minutes, each once, and finish them. */
    observe: async (minutes: number) => {
      for (let index = 0; index < minutes; index += 1) {
        await service.uptime.tick();
        clock.now += MINUTE_MS;
      }
    },
    /** The host was not running for these minutes. */
    skip: (minutes: number) => {
      clock.now += minutes * MINUTE_MS;
    },
    async judgement(eventId: string, teamId: string): Promise<RecoveryJudgement> {
      const detail = await admin("GET", `/events/${eventId}`);
      const teams = detail.body.teams as { teamId: string; recovery: RecoveryJudgement[] }[];
      const judged = teams.find((entry) => entry.teamId === teamId)?.recovery[0];
      if (!judged) throw new Error("Missing recovery judgement");
      return judged;
    },
    /** A host restart over the same database file. */
    reopen() {
      store.close();
      store = new HostStore(new Database(databasePath));
      service = open();
    },
    close() {
      store.close();
      rmSync(directory, { recursive: true, force: true });
    },
  };
}

export type DivisionHost = Awaited<ReturnType<typeof divisionHost>>;
