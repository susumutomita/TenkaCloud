import { createCipheriv, createDecipheriv, hkdfSync, randomBytes } from "node:crypto";

/**
 * Issue #3529: the participant portal's short-lived bearer.
 *
 * The browser hands the long-lived team login key over once and keeps only this token. The token
 * is stateless: the login key travels inside it, sealed with AES-256-GCM under a key only the
 * server holds. The server opens it at its entry and looks the team up by that login key as
 * before, so rotating a team's key revokes every token issued for the old one.
 *
 * A signature keyed by the stored credential was rejected: the SQL backends keep only a digest of
 * the login key, so whoever could read the database could then forge a bearer.
 *
 * The participant Lambdas import this file; the Rust host has its own
 * implementation of the same token (rust/crates/core). Keep it free of
 * runtime dependencies beyond node:crypto.
 */

/** Absolute lifetime. A session is never extended; the participant signs in again. */
export const PORTAL_SESSION_TTL_MS = 12 * 60 * 60 * 1000;

const PREFIX = "tcps1.";
/** Bound into both the derived key and every token, so another use of the secret cannot pass here. */
const PURPOSE = "TenkaCloud participant portal session v1";
const NONCE_BYTES = 12;
const TAG_BYTES = 16;
const EXPIRY_BYTES = 8;
const LOGIN_KEY = /^[A-Za-z0-9_-]{1,64}$/u;
const FRAME_BYTES = NONCE_BYTES + EXPIRY_BYTES + TAG_BYTES;
/** One-character to 64-character login keys, in unpadded base64url. */
const TOKEN = /^tcps1\.([A-Za-z0-9_-]{50,134})$/u;

export interface IssuedPortalSession {
  readonly token: string;
  /** Unix milliseconds. */
  readonly expiresAt: number;
}

export type OpenedPortalSession =
  | { readonly status: "active"; readonly loginKey: string }
  /** Authentic, but past its lifetime. */
  | { readonly status: "expired" }
  | { readonly status: "invalid" };

export interface PortalSessionSealer {
  seal(loginKey: string, now: number): IssuedPortalSession;
  open(token: string, now: number): OpenedPortalSession;
}

/** Recognises the format only; it says nothing about authenticity. */
export function isPortalSessionToken(value: string): boolean {
  return value.startsWith(PREFIX);
}

/** `secret` must carry at least 256 bits of entropy; both servers check theirs when they load it. */
export function createPortalSessionSealer(secret: string): PortalSessionSealer {
  const key = Buffer.from(hkdfSync("sha256", secret, "", PURPOSE, 32));
  const purpose = Buffer.from(PURPOSE);
  return {
    seal(loginKey, now) {
      if (!LOGIN_KEY.test(loginKey)) throw new Error("Unsupported team login key format.");
      const expiresAt = now + PORTAL_SESSION_TTL_MS;
      const expiry = Buffer.alloc(EXPIRY_BYTES);
      expiry.writeBigUInt64BE(BigInt(expiresAt));
      const nonce = randomBytes(NONCE_BYTES);
      const cipher = createCipheriv("aes-256-gcm", key, nonce, { authTagLength: TAG_BYTES });
      cipher.setAAD(purpose);
      const sealed = Buffer.concat([
        nonce,
        cipher.update(expiry),
        cipher.update(loginKey, "ascii"),
        cipher.final(),
        cipher.getAuthTag(),
      ]);
      return { token: PREFIX + sealed.toString("base64url"), expiresAt };
    },
    open(token, now) {
      const encoded = TOKEN.exec(token)?.[1];
      if (!encoded) return { status: "invalid" };
      const sealed = Buffer.from(encoded, "base64url");
      // Unused trailing bits decode to the same bytes; only the spelling we issued is accepted.
      if (sealed.length <= FRAME_BYTES || sealed.toString("base64url") !== encoded)
        return { status: "invalid" };
      const decipher = createDecipheriv("aes-256-gcm", key, sealed.subarray(0, NONCE_BYTES), {
        authTagLength: TAG_BYTES,
      });
      decipher.setAAD(purpose);
      decipher.setAuthTag(sealed.subarray(-TAG_BYTES));
      let payload: Buffer;
      try {
        payload = Buffer.concat([
          decipher.update(sealed.subarray(NONCE_BYTES, -TAG_BYTES)),
          decipher.final(),
        ]);
      } catch {
        return { status: "invalid" };
      }
      if (payload.readBigUInt64BE(0) <= BigInt(now)) return { status: "expired" };
      return { status: "active", loginKey: payload.toString("ascii", EXPIRY_BYTES) };
    },
  };
}
