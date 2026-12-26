import type { CoreApiClient } from "@tenkacloud/web-kit";
import type { IdTokenClaims } from "../auth/claims";

export interface ApiClient extends CoreApiClient {
  /** Who uses it. */
  readonly memberId?: string;
  /** Absent in the demo, where everybody may. */
  readonly mayEdit?: boolean;
  readonly organizerRole?: IdTokenClaims["custom:organizerRole"];
  /** False where participants sign in one by one and a team's key opens nothing. */
  readonly teamKeys?: boolean;
}
