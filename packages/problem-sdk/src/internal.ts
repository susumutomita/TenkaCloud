/**
 * @tenkacloud/problem-sdk/internal — the Core-monorepo-only entrypoint.
 *
 * NOT part of the public authoring contract (`@tenkacloud/problem-sdk`). The scripts of
 * this repository read the manifest rules from here. External Pack authors must depend on
 * the package root instead.
 */

export type { PackManifest } from "./manifest.js";
export { PACK_PROVIDERS, parsePackManifest, satisfiesCoreRange } from "./manifest.js";
