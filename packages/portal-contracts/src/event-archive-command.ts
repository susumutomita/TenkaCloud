/** Shared archive command; each adapter retains its own atomic mutation and HTTP result. */
export interface EventArchiveCommandPort<Request, Response> {
  readonly archive: (request: Request) => Promise<Response>;
}

/** States an event can be archived from, as the repository conditions check them. */
export const ARCHIVABLE_EVENT_STATUSES = ["DRAFT", "ENDED", "TEARDOWN"] as const;
