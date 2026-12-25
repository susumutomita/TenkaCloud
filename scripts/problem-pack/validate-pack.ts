/**
 * [Problem Packs / Issue #2088 → #2106] Standalone, offline pack validator.
 *
 * `validatePackDirectory` moved into `@tenkacloud/problem-sdk` (single source of
 * truth, also the public authoring contract) and is re-exported here for its
 * callers (downloaded-catalog, snapshot, lifecycle).
 */

export { validatePackDirectory } from "@tenkacloud/problem-sdk/internal";
