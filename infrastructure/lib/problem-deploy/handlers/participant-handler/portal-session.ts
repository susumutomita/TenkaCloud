import {
  createPortalSessionSealer,
  type PortalSessionSealer,
} from "@TenkaCloud/trust-bridge/portal-session";
import { GetSecretValueCommand, SecretsManagerClient } from "@aws-sdk/client-secrets-manager";

/** The stack generates 64 alphanumeric characters (`PortalSessionSecret`). */
const SECRET = /^[A-Za-z0-9]{64}$/u;

let sealer: Promise<PortalSessionSealer> | undefined;

async function loadSealer(): Promise<PortalSessionSealer> {
  const secretArn = process.env.PORTAL_SESSION_SECRET_ARN;
  if (!secretArn) throw new Error("PORTAL_SESSION_SECRET_ARN is not configured.");
  const secrets = new SecretsManagerClient({ ignoreConfiguredEndpointUrls: true });
  const { SecretString } = await secrets.send(new GetSecretValueCommand({ SecretId: secretArn }));
  // Never put the value in the message; callers log it.
  if (!SECRET.test(SecretString ?? "")) throw new Error("Portal session secret is malformed.");
  return createPortalSessionSealer(SecretString as string);
}

/**
 * Issue #3529: opens and issues participant session tokens. The secret is read once per Lambda
 * instance. A failed read is not kept, so the next request tries again; until then every
 * participant request answers 5xx rather than accepting an unsealed credential.
 */
export function portalSessionSealer(): Promise<PortalSessionSealer> {
  sealer ??= loadSealer().catch((error: unknown) => {
    sealer = undefined;
    throw error;
  });
  return sealer;
}
