import type { OrganizerRole } from "./organizer-access";

export interface OrganizerIdentityRecord {
  readonly role: OrganizerRole;
  /** The only sign-in local hosting offers; older password and SAML sessions never authenticate. */
  readonly authMethod: "host-key";
}
declare const authenticatedOrganizer: unique symbol;
/** Issued only after the session, its expiry and organizer-key version have been checked. */
export type OrganizerPrincipal = OrganizerIdentityRecord & {
  readonly [authenticatedOrganizer]: true;
};
