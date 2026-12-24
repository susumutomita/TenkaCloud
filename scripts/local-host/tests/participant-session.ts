import type { PortalSessionResponse } from "../../../packages/portal-contracts/src/index";
import type { ApiRequest, ApiResponse } from "../../lib/hosting-api";
import type { HostingDomain } from "../hosting-domain";

type ParticipantApi = Pick<HostingDomain, "participant">;

/** Trade a team login key for the session token, as the portal does at sign-in. */
export async function signIn(service: ParticipantApi, loginKey: string): Promise<string> {
  const response = await service.participant({
    method: "POST",
    path: "/portal/session",
    query: new URLSearchParams(),
    body: {},
    token: loginKey,
  });
  return (response.body as PortalSessionResponse).token;
}

/** `service.participant` for a test whose request names its team by login key. */
export async function asTeam(service: ParticipantApi, request: ApiRequest): Promise<ApiResponse> {
  return service.participant({ ...request, token: await signIn(service, request.token) });
}

/**
 * The bearer for an HTTP request to a participant route when the test names its team by login key.
 * A credential the host refuses is returned unchanged, so the test sees the route's own refusal.
 */
export async function portalBearer(portalOrigin: string, credential: string): Promise<string> {
  const response = await fetch(`${portalOrigin}/api/portal/session`, {
    method: "POST",
    headers: { authorization: `Bearer ${credential}` },
  });
  if (response.status !== 200) return credential;
  return ((await response.json()) as PortalSessionResponse).token;
}
