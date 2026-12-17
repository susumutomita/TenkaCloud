import assert from "node:assert/strict";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  addArm64IsolationHeaders,
  readArm64PagesRelease,
} from "../../landing/stage-arm64-pages-release.mjs";
import { stageKeepItColdProduction } from "../../landing/stamp-asset-versions";

const root = resolve(import.meta.dir, "../../..");
const [cold, fallback, site, pin] = process.argv.slice(2);
assert.ok(cold && fallback && site && /^[a-f0-9]{64}$/.test(pin ?? "") && !existsSync(site));
const arm64 = readArm64PagesRelease(cold, pin);
mkdirSync(site, { mode: 0o700 });
stageKeepItColdProduction(
  join(site, "keep-it-cold"),
  join(fallback, "release"),
  join(fallback, "release-sources"),
  join(fallback, "console-workspace"),
  arm64,
);
copyFileSync(join(root, "landing/_routes.json"), join(site, "_routes.json"));
const headers = join(root, "landing/_headers");
writeFileSync(
  join(site, "_headers"),
  addArm64IsolationHeaders(existsSync(headers) ? readFileSync(headers, "utf8") : ""),
  { flag: "wx" },
);
