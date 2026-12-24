import { PORTAL_SESSION_TTL_MS } from "@TenkaCloud/trust-bridge/portal-session";
import { createHash } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ParticipantSharedResources } from "../../lib/problem-deploy/handlers/participant-handler/shared";
import { participantRateLimiter } from "../../lib/problem-deploy/handlers/shared/rate-limiter";
import { servePortalSessionSecret, sessionHeader } from "./portal-session.test-helpers";

/** Issue #3529: the login key is exchanged once; every other route accepts only its session. */
const lookup = vi.hoisted(() => ({ loginKey: "" }));
vi.mock("../../lib/problem-deploy/handlers/participant-handler/shared", () => ({
  buildParticipantSharedResources: (): Partial<ParticipantSharedResources> => ({}),
  queryTeamItems: vi.fn(async () => []),
}));
vi.mock("../../lib/problem-deploy/handlers/participant-handler/lookup", () => ({
  lookupTeamByLoginKey: async (_shared: unknown, loginKey: string) =>
    loginKey === lookup.loginKey ? { team: { teamName: "Alpha" }, problems: [] } : undefined,
}));

const key = (seed: string) => createHash("sha256").update(seed).digest("base64url");
const TEAM_KEY = key("team");
const NOW = new Date("2026-01-01T00:00:00Z");

async function load() {
  vi.resetModules();
  const participant = await import("../../lib/problem-deploy/handlers/participant-handler/index");
  const coordination = await import(
    "../../lib/problem-deploy/handlers/coordination-dispatcher-handler/index"
  );
  const exchange = (loginKey: string) =>
    participant.app.request("/portal/session", {
      method: "POST",
      headers: { authorization: `Bearer ${loginKey}` },
    });
  return {
    exchange,
    me: (headers: Record<string, string>) => participant.app.request("/portal/me", { headers }),
    projection: (headers: Record<string, string>) =>
      coordination.app.request("/portal/me/coordination/projection", { headers }),
  };
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
  lookup.loginKey = TEAM_KEY;
  participantRateLimiter.reset();
  servePortalSessionSecret();
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("participant session (#3529)", () => {
  it("exchanges the login key for a 12-hour token that both participant APIs accept", async () => {
    const api = await load();
    const response = await api.exchange(TEAM_KEY);

    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toContain("no-store");
    const session = await response.json();
    expect(session).toEqual({
      token: expect.any(String),
      expiresAt: NOW.getTime() + PORTAL_SESSION_TTL_MS,
    });
    expect(session.token).not.toContain(TEAM_KEY);
    const headers = { authorization: `Bearer ${session.token}` };
    expect((await api.me(headers)).status).toBe(200);
    // Past authentication: this deployment has no coordination problem for the team.
    expect((await api.projection(headers)).status).not.toBe(401);
  });

  it("answers 401 to the raw key, unknown, changed and expired credentials", async () => {
    const api = await load();
    expect((await api.exchange(key("someone else"))).status).toBe(401);
    const { authorization } = sessionHeader(TEAM_KEY);
    // A token cannot be traded for a fresh one, so 12 hours stays absolute.
    expect((await api.exchange(authorization.slice("Bearer ".length))).status).toBe(401);

    for (const request of [api.me, api.projection]) {
      for (const value of [
        `Bearer ${TEAM_KEY}`,
        `${authorization.slice(0, -4)}AAAA`,
        "Bearer tcps1.AAAA",
      ]) {
        const denied = await request({ authorization: value });
        expect(denied.status, value).toBe(401);
        expect(await denied.json()).toEqual({ error: "unauthorized" });
      }
      const expired = await request(sessionHeader(TEAM_KEY, NOW.getTime() - PORTAL_SESSION_TTL_MS));
      expect(expired.status).toBe(401);
      expect(await expired.json()).toEqual({ error: "session_expired" });
    }
  });

  it("revokes issued tokens as soon as the team's key changes", async () => {
    const api = await load();
    const headers = sessionHeader(TEAM_KEY);
    expect((await api.me(headers)).status).toBe(200);
    lookup.loginKey = key("rotated");
    expect((await api.me(headers)).status).toBe(401);
  });

  it("limits exchanges per key like other writes", async () => {
    const api = await load();
    const statuses = [];
    for (let count = 0; count < 11; count += 1)
      statuses.push((await api.exchange(TEAM_KEY)).status);
    expect(statuses).toEqual([...Array<number>(10).fill(200), 429]);
  });

  it("fails loudly without its secret, then recovers, and reads it once", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const secret = servePortalSessionSecret("too short");
    const api = await load();
    expect((await api.exchange(TEAM_KEY)).status).toBe(500);
    expect((await api.me(sessionHeader(TEAM_KEY))).status).toBe(500);
    expect(JSON.stringify(log.mock.calls)).toContain("Portal session secret is malformed.");
    expect(JSON.stringify(log.mock.calls)).not.toContain("too short");
    expect(secret).toHaveBeenCalledTimes(2);

    secret.mockRestore();
    const restored = servePortalSessionSecret();
    expect((await api.exchange(TEAM_KEY)).status).toBe(200);
    expect((await api.me(sessionHeader(TEAM_KEY))).status).toBe(200);
    expect(restored).toHaveBeenCalledTimes(1);
  });
});
