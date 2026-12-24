import { createPortalSessionSealer } from "@TenkaCloud/trust-bridge/portal-session";
import { SecretsManagerClient } from "@aws-sdk/client-secrets-manager";
import { vi } from "vitest";

const SECRET = "TestOnlyPortalSessionSecret".padEnd(64, "0");
const sealer = createPortalSessionSealer(SECRET);

/** Answers the handlers' own secret read, so tests run the production loader without AWS. */
export function servePortalSessionSecret(secret: string | undefined = SECRET) {
  process.env.PORTAL_SESSION_SECRET_ARN =
    "arn:aws:secretsmanager:ap-northeast-1:111111111111:secret:PortalSessionSecret-test";
  return vi
    .spyOn(SecretsManagerClient.prototype, "send")
    .mockImplementation(async () => ({ SecretString: secret }));
}

/** The header a browser sends after exchanging `loginKey`. */
export function sessionHeader(loginKey: string, issuedAt = Date.now()): { authorization: string } {
  return { authorization: `Bearer ${sealer.seal(loginKey, issuedAt).token}` };
}
