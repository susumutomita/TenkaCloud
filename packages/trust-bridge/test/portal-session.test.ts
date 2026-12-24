import { createCipheriv, hkdfSync, randomBytes } from "node:crypto";
import { describe, expect, it } from "vitest";
import {
  createPortalSessionSealer,
  isPortalSessionToken,
  PORTAL_SESSION_TTL_MS,
} from "../src/portal-session.js";

const SECRET = randomBytes(32).toString("base64url");
const LOGIN_KEY = randomBytes(32).toString("base64url");
const NOW = 1_800_000_000_000;
const PURPOSE = "TenkaCloud participant portal session v1";
const sealer = createPortalSessionSealer(SECRET);

/** The same construction as the module, with one ingredient swapped. */
function sealed(purpose: { key?: string; aad?: string } = {}): string {
  const key = Buffer.from(hkdfSync("sha256", SECRET, "", purpose.key ?? PURPOSE, 32));
  const nonce = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, nonce);
  cipher.setAAD(Buffer.from(purpose.aad ?? PURPOSE));
  const payload = Buffer.alloc(8);
  payload.writeBigUInt64BE(BigInt(NOW + 1000));
  const body = [nonce, cipher.update(payload), cipher.update(LOGIN_KEY), cipher.final()];
  return `tcps1.${Buffer.concat([...body, cipher.getAuthTag()]).toString("base64url")}`;
}

describe("portal session token (#3529)", () => {
  it("opens to the login key it was issued for, without showing that key", () => {
    const issued = sealer.seal(LOGIN_KEY, NOW);

    expect(issued.expiresAt).toBe(NOW + PORTAL_SESSION_TTL_MS);
    expect(isPortalSessionToken(issued.token)).toBe(true);
    expect(issued.token).not.toContain(LOGIN_KEY);
    expect(sealer.open(issued.token, NOW)).toEqual({ status: "active", loginKey: LOGIN_KEY });
    // A second process with the same secret accepts it; there is no shared table.
    expect(createPortalSessionSealer(SECRET).open(issued.token, NOW)).toEqual({
      status: "active",
      loginKey: LOGIN_KEY,
    });
    expect(sealer.seal(LOGIN_KEY, NOW).token).not.toBe(issued.token);
  });

  it("expires exactly at expiresAt, and says so only for an authentic token", () => {
    const { token, expiresAt } = sealer.seal(LOGIN_KEY, NOW);

    expect(sealer.open(token, expiresAt - 1).status).toBe("active");
    expect(sealer.open(token, expiresAt)).toEqual({ status: "expired" });
    const other = createPortalSessionSealer(randomBytes(32).toString("base64url"));
    expect(other.open(token, expiresAt)).toEqual({ status: "invalid" });
  });

  it("rejects every single-character change", () => {
    const { token } = sealer.seal(LOGIN_KEY, NOW);

    for (let index = 0; index < token.length; index += 1) {
      const changed = `${token.slice(0, index)}${token[index] === "A" ? "B" : "A"}${token.slice(index + 1)}`;
      expect(sealer.open(changed, NOW), `character ${String(index)}`).toEqual({
        status: "invalid",
      });
    }
  });

  it("rejects a token sealed with the same secret for another purpose or version", () => {
    expect(sealer.open(sealed(), NOW).status).toBe("active");
    expect(sealer.open(sealed({ key: "another purpose" }), NOW).status).toBe("invalid");
    expect(sealer.open(sealed({ aad: "another purpose" }), NOW).status).toBe("invalid");
    expect(sealer.open(sealed().replace("tcps1.", "tcps2."), NOW).status).toBe("invalid");
  });

  it("rejects other formats and lengths, including the raw login key", () => {
    const { token } = sealer.seal(LOGIN_KEY, NOW);
    for (const value of [
      "",
      LOGIN_KEY,
      "tcps1.",
      token.slice(0, 60),
      `${token}=`,
      `${token}\n`,
      ` ${token}`,
      `tcps1.${"A".repeat(50)}`,
      `tcps1.${"A".repeat(4000)}`,
    ])
      expect(sealer.open(value, NOW)).toEqual({ status: "invalid" });
  });

  it("seals only bounded login keys", () => {
    for (const key of ["A", "A".repeat(64)])
      expect(sealer.open(sealer.seal(key, NOW).token, NOW)).toEqual({
        status: "active",
        loginKey: key,
      });
    for (const key of ["", "A".repeat(65), "鍵", "a b"])
      expect(() => sealer.seal(key, NOW)).toThrow("Unsupported team login key format.");
  });
});
