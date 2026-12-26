import { createCoreApiClient } from "@tenkacloud/web-kit";
import { useMemo } from "react";
import { useAuth } from "../auth/AuthProvider";
import { decodeIdToken, mayEdit } from "../auth/claims";
import { type AppConfig, isLocalHost } from "../config";
import type { ApiClient } from "./client-contract";
// Issue #1954: demo mode の fixture client (call-time のみ参照)。
import { createDemoApiClient } from "./demo-client";

// Issue #2226: fetch->ApiError plumbing + the get/post/put/patch/del/delJson method
// superset live in @tenkacloud/web-kit's createCoreApiClient; re-exported here so
// existing imports of ApiError from this module are unchanged.
export { ApiError } from "@tenkacloud/web-kit";
export type { ApiClient } from "./client-contract";

export function createApiClient(baseUrl: string, idToken: string): ApiClient {
  const claims = decodeIdToken(idToken);
  return {
    ...createCoreApiClient(baseUrl, idToken),
    mayEdit: mayEdit(claims),
    memberId: claims?.sub,
    organizerRole: claims?.["custom:organizerRole"],
    teamKeys: claims?.["custom:teamKeys"] !== false,
  };
}

export function canMutateTenant(apiClient: ApiClient | null): boolean {
  return apiClient !== null && (apiClient.mayEdit ?? true);
}

export function canManageConnections(config: AppConfig, apiClient: ApiClient | null): boolean {
  if (!canMutateTenant(apiClient)) return false;
  // No other role may manage the competitor-account trust relationship.
  return !isLocalHost(config) || apiClient?.organizerRole === "Admin";
}

export function useApiClient(config: AppConfig): ApiClient | null {
  const auth = useAuth();
  return useMemo(() => {
    // Issue #1954: demo mode は fixture client に差し替え (実 AWS / backend を叩かない)。
    if (config.mode === "demo") return createDemoApiClient();
    return auth.tokens ? createApiClient(config.apiBaseUrl, auth.tokens.idToken) : null;
  }, [auth.tokens, config.apiBaseUrl, config.mode]);
}
