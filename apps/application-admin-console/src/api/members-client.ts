import type { ApiClient } from "./client";

/** People of one organization on a shared service, and what they may do. */

export const ORGANIZER_ROLES = ["Admin", "Operator", "Viewer"] as const;
export type OrganizerRole = (typeof ORGANIZER_ROLES)[number];

export interface MemberTeam {
  readonly eventId: string;
  readonly teamId: string;
  readonly teamName?: string;
}

export interface Member {
  readonly memberId: string;
  readonly label?: string;
  readonly role?: OrganizerRole;
  readonly enabled: boolean;
  readonly teams: readonly MemberTeam[];
  readonly createdAt: string;
  readonly signedInAt: string;
  /** What a cloud issued already goes on until then, also for somebody who was shown out. */
  readonly cloudAccessUntil?: string;
}

export interface Invitation extends Partial<MemberTeam> {
  readonly invitationId: string;
  readonly label?: string;
  readonly role?: OrganizerRole;
  readonly status: "open" | "used" | "revoked" | "expired";
  readonly createdAt: string;
  readonly expiresAt: string;
  /** Only in the answer that creates it. */
  readonly code?: string;
}

export type InvitationRequest =
  | { readonly role: OrganizerRole; readonly label?: string; readonly hours: number }
  | {
      readonly eventId: string;
      readonly teamIds?: readonly string[];
      readonly perTeam: number;
      /** Numbered where several people are invited at once. */
      readonly label?: string;
      readonly hours: number;
    };

export interface HistoryEntry {
  readonly at: string;
  readonly actor: string;
  readonly action: string;
  readonly target: string;
  readonly cloudAccessUntil?: string;
}

export type IdentityProvider =
  | { readonly configured: false }
  | {
      readonly configured: true;
      readonly issuer: string;
      readonly clientId: string;
      readonly hasClientSecret: boolean;
      readonly participants: boolean;
      readonly inForce: boolean;
    };

export interface IdentityProviderRequest {
  readonly issuer: string;
  readonly clientId: string;
  /** Absent: the stored one stays. */
  readonly clientSecret?: string;
  readonly participants: boolean;
}

interface Items<T> {
  readonly items: readonly T[];
}

const member = (id: string) => `members/${encodeURIComponent(id)}`;

export const listMembers = (client: ApiClient) => client.get<Items<Member>>("members");
export const changeMember = (
  client: ApiClient,
  id: string,
  change: { readonly role: OrganizerRole } | { readonly label: string },
) => client.patch<Member>(member(id), change);
export const showOut = (client: ApiClient, id: string) => client.delJson<Member>(member(id));
export const listInvitations = (client: ApiClient) => client.get<Items<Invitation>>("invitations");
export const invite = (client: ApiClient, request: InvitationRequest) =>
  client.post<Items<Invitation>>("invitations", request);
export const withdraw = (client: ApiClient, id: string) =>
  client.delJson<Invitation>(`invitations/${encodeURIComponent(id)}`);
export const readHistory = (client: ApiClient, before?: number) =>
  client.get<Items<HistoryEntry> & { readonly before?: number }>(
    before === undefined ? "history" : `history?before=${before}`,
  );
export const readIdentityProvider = (client: ApiClient) =>
  client.get<IdentityProvider>("identity-provider");
export const writeIdentityProvider = (client: ApiClient, request: IdentityProviderRequest) =>
  client.put<IdentityProvider>("identity-provider", request);
