import { expect, test } from "bun:test";
import {
  createPortalSessionSealer,
  PORTAL_SESSION_TTL_MS,
} from "../../../packages/trust-bridge/src/portal-session";
import { signIn } from "./participant-session";
import { terminalFixture } from "./terminal-fixture";

/** Real HTTP listener, SQLite and rate limiter; only the problem runtime is synthetic. */
async function portal() {
  const f = await terminalFixture();
  const call = async (path: string, bearer: string, method = "GET") => {
    const response = await fetch(`${f.participant.origin}/api${path}`, {
      method,
      headers: { authorization: `Bearer ${bearer}` },
    });
    return { status: response.status, body: (await response.json()) as Record<string, unknown> };
  };
  return { ...f, call };
}

test("the login key buys a session token, and only that token opens the participant API", async () => {
  const f = await portal();
  try {
    const key = f.a.team.loginKey;
    expect((await f.call("/portal/me", key)).status).toBe(401);
    expect((await f.call("/portal/session", "wrong-key", "POST")).status).toBe(401);
    const exchanged = await f.call("/portal/session", key, "POST");
    expect(exchanged.status).toBe(200);
    expect(exchanged.body).toEqual({
      token: expect.stringMatching(/^tcps1\./u),
      expiresAt: expect.any(Number),
    });
    const token = String(exchanged.body.token);
    expect(token).not.toContain(key);
    expect((await f.call("/portal/me", token)).status).toBe(200);
    // A session cannot be traded for a fresh one, so twelve hours stays the limit.
    expect((await f.call("/portal/session", token, "POST")).status).toBe(401);
  } finally {
    await f.close();
  }
});

test("a tampered or foreign token is refused, and rotating the key ends its sessions", async () => {
  const f = await portal();
  try {
    const token = await signIn(f.service, f.a.team.loginKey);
    const flipped = token.at(-6) === "A" ? "B" : "A";
    const foreign = createPortalSessionSealer("another-host").seal(f.a.team.loginKey, Date.now());
    for (const refused of [`${token.slice(0, -6)}${flipped}${token.slice(-5)}`, foreign.token])
      expect((await f.call("/portal/me", refused)).status).toBe(401);
    expect((await f.call("/portal/me", token)).status).toBe(200);
    f.store.putTeam({ ...f.a.team, loginKey: "rotated-key" });
    expect((await f.call("/portal/me", token)).status).toBe(401);
  } finally {
    await f.close();
  }
});

test("expired sessions get a distinct 401 and never lock the address out of signing in again", async () => {
  const f = await portal();
  try {
    const token = await signIn(f.service, f.a.team.loginKey);
    f.advance(PORTAL_SESSION_TTL_MS);
    for (let request = 0; request < 12; request += 1)
      expect(await f.call("/portal/me", token)).toMatchObject({
        status: 401,
        body: { kind: "session_expired" },
      });
    expect((await f.call("/portal/session", f.a.team.loginKey, "POST")).status).toBe(200);
  } finally {
    await f.close();
  }
});
