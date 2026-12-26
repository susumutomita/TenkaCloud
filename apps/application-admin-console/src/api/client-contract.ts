import type { CoreApiClient } from "@tenkacloud/web-kit";
import type { IdTokenClaims, TenantConsoleAccess } from "../auth/claims";

export interface ApiClient extends CoreApiClient {
  /** Who uses it. */
  readonly memberId?: string;
  readonly tenantAccess?: TenantConsoleAccess;
  readonly organizerRole?: IdTokenClaims["custom:organizerRole"];
  readonly cloudOrganizerRole?: IdTokenClaims["custom:userRole"];
  /** False where participants sign in one by one and a team's key opens nothing. */
  readonly teamKeys?: boolean;
}
