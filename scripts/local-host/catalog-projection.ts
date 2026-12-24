import { metadataToEntry } from "../../packages/portal-contracts/src/problem-catalog.js";
import { publicMetadata } from "./browser-metadata.js";

/** What the builds of both web applications contain of a problem; never author-only content. */
export function publicProblemMetadata(metadata: Record<string, unknown>, directory: string) {
  const projected = publicMetadata(JSON.stringify(metadata), `${directory}/metadata.json`);
  if (!projected) throw new Error("Problem metadata cannot be projected into the hosting catalog");
  return JSON.parse(projected);
}

/** Persist exactly the public browser projection with an event, never author-only content. */
export function publicCatalogEntry(metadata: Record<string, unknown>, directory: string) {
  return metadataToEntry(publicProblemMetadata(metadata, directory));
}
