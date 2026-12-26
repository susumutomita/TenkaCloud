import { cookieSession } from "@tenkacloud/web-kit/cookie-session";
import { portalFetch } from "./fetch";

/** Stands in for the session that a cookie holds. */
export const MEMBER_SESSION = cookieSession({});

export interface MemberTeam {
  readonly eventId: string;
  readonly eventName: string;
  readonly eventStatus: string;
  readonly teamId: string;
  readonly teamName?: string;
}

/** Somebody who signed in with their organization, and the teams they were invited to. */
export interface MemberSession {
  readonly memberId: string;
  /** Unix milliseconds. */
  readonly expiresAt: number;
  readonly teams: readonly MemberTeam[];
  /** The team they play for now. */
  readonly teamId?: string;
}

export async function getMemberSession(apiBaseUrl: string): Promise<MemberSession> {
  return (await portalFetch<MemberSession>(
    apiBaseUrl,
    "portal/session",
    MEMBER_SESSION,
  )) as MemberSession;
}

export async function chooseMemberTeam(apiBaseUrl: string, teamId: string): Promise<void> {
  await portalFetch(apiBaseUrl, "portal/session/team", MEMBER_SESSION, {
    method: "POST",
    body: { teamId },
  });
}
