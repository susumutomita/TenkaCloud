import { portalFetch } from "./fetch";
import { MEMBER_SESSION } from "./member";

/** A seat of one's own for a limited time, and the key that opens it. */
export interface PracticeSeat {
  readonly teamLoginKey: string;
  readonly minutes: number;
}

/** `POST /portal/practice`. The one request that needs neither a key nor an invitation. */
export async function takePracticeSeat(apiBaseUrl: string): Promise<PracticeSeat> {
  return (await portalFetch<PracticeSeat>(apiBaseUrl, "portal/practice", MEMBER_SESSION, {
    method: "POST",
  })) as PracticeSeat;
}
