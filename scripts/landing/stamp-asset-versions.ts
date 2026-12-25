import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import {
  readPracticePack,
  readWorkspaceConsole,
  withPracticeLauncher,
} from "./keep-it-cold-practice";
import { readPracticeSources, writePracticeSources } from "./keep-it-cold-release";
import {
  addArm64IsolationHeaders,
  licenseLinks,
  readArm64PagesRelease,
  stageArm64PagesRelease,
} from "./stage-arm64-pages-release.mjs";

/**
 * Puts the Keep It Cold exercise into `landing/keep-it-cold`, as the web site serves it. The site
 * itself is another repository, which takes this directory through `bun run build:site`.
 */

const root = join(import.meta.dir, "../..");
const landing = join(root, "landing");

function assetVersion(content: string | Buffer): string {
  // Cache-buster fingerprint, not a security control: the digest only has to change when
  // the asset's bytes change, and it ends up in a `?v=` query string. Collision
  // resistance buys nothing here.

  return createHash("sha1").update(content).digest("hex").slice(0, 10);
}

const WEB_REFERENCE = /(["'])(\.\/[^"'?\s]+\.(?:js|css))(?:\?v=[a-f0-9]{10})?\1/g;

function webVersion(files: Record<string, string>): string {
  return assetVersion(
    Object.keys(files)
      .sort((a, b) => a.localeCompare(b, "en"))
      .map(
        (name) =>
          `${name}\0${files[name].replace(/(\.\/[^"'?\s]+\.(?:js|css))\?v=[a-f0-9]{10}/g, "$1")}`,
      )
      .join("\0"),
  );
}

function stampWebFile(
  source: string,
  name: string,
  files: Record<string, string>,
  version: string,
): string {
  return source.replace(WEB_REFERENCE, (match, quote: string, path: string) => {
    const target = posix.join(posix.dirname(name), path);
    return Object.hasOwn(files, target) ? `${quote}${path}?v=${version}${quote}` : match;
  });
}

function webFiles(directory: string): Record<string, string> {
  const files: Record<string, string> = {};
  function visit(relative = "") {
    for (const entry of readdirSync(join(directory, relative), { withFileTypes: true })) {
      const name = posix.join(relative, entry.name);
      if (entry.isDirectory()) visit(name);
      else if (/\.(?:js|css)$/.test(name))
        files[name] = readFileSync(join(directory, name), "utf8");
    }
  }
  visit();
  return files;
}

// Build the same browser-only game from its canonical source; do not ship tests or fixtures.
export function stageKeepItCold(
  destination: string,
  packDirectory = join(root, "examples/keep-it-cold/practice/release"),
) {
  stageVerifiedKeepItCold(destination, readPracticePack(packDirectory));
}

function stageVerifiedKeepItCold(
  destination: string,
  pack: ReturnType<typeof readPracticePack>,
  arm64?: ReturnType<typeof readArm64PagesRelease>,
) {
  let practiceHref: string | null = null;
  if (arm64) practiceHref = `./${arm64.path}/`;
  else if (pack) practiceHref = `./practice/${pack.id}/`;
  const practiceConfig =
    `export const practiceHref = ${JSON.stringify(practiceHref)};\n` +
    (arm64 ? 'export const practiceEntry = "arm64-practice.mjs";\n' : "");
  const source = join(root, "examples/keep-it-cold/web");
  const files = {
    ...webFiles(source),
    "brand.css": readFileSync(join(root, "packages/web-kit/src/brand/brand.css"), "utf8"),
    "practice-config.js": practiceConfig,
  };
  const version = webVersion(files);
  const targets = {
    ...files,
    "index.html": readFileSync(join(source, "index.html"), "utf8"),
    "api-reference.html": readFileSync(join(source, "api-reference.html"), "utf8"),
  };
  mkdirSync(destination, { recursive: true });
  for (const [name, content] of Object.entries(targets)) {
    const path = join(destination, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, stampWebFile(content, name, files, version));
  }
  const practiceTarget = join(destination, "practice");
  rmSync(practiceTarget, { recursive: true, force: true });
  if (!pack) return;
  for (const [name, bytes] of pack.entries) {
    const path = join(practiceTarget, pack.id, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, bytes);
  }
}

export function stageKeepItColdProduction(
  destination: string,
  packDirectory = join(root, "examples/keep-it-cold/practice/release"),
  sourceDirectory = join(root, "examples/keep-it-cold/practice/release-sources"),
  consoleDirectory?: string,
  arm64?: ReturnType<typeof readArm64PagesRelease>,
) {
  if (arm64 && !existsSync(packDirectory))
    throw new Error("Keep It Cold requires the pinned fallback pack");
  if (!existsSync(packDirectory)) {
    stageKeepItCold(destination, packDirectory);
    rmSync(join(destination, "sources"), { recursive: true, force: true });
    return;
  }
  const sources = readPracticeSources(sourceDirectory);
  const pack = readPracticePack(packDirectory);
  const notices = pack?.entries.find(([name]) => name === "THIRD_PARTY_NOTICES.txt")?.[1];
  const notice = notices?.toString("utf8") ?? "";
  if (
    notice.includes("not a distribution package") ||
    notice.includes("Private QA only") ||
    !notice.split("\n").includes("Corresponding sources: ../../sources/") ||
    !notice.split("\n").includes(`Source archive SHA-256: ${sources.sha256}`)
  ) {
    throw new Error(
      "Keep It Cold production notices must pin and link to the staged corresponding sources",
    );
  }
  if (!pack) throw new Error("Keep It Cold practice pack disappeared during verification");
  // The pin and corresponding-source checks above cover all packaged artifacts.
  // Use the same pinned xterm packages as the participant portal. Include the
  // MIT licenses and hash all of the actual served bytes into the release URL.
  const terminalModules = new Map<string, Buffer>();
  for (const [name, path] of Object.entries({
    "shared-practice.mjs": "examples/keep-it-cold/practice/shared-practice.mjs",
    // These first-party modules must match the launcher protocol, not the pinned VM pack.
    "console-mailbox.mjs": "examples/keep-it-cold/practice/console-mailbox.mjs",
    "parity.mjs": "examples/keep-it-cold/practice/parity.mjs",
    "recovery-runtime.mjs": "examples/keep-it-cold/practice/recovery-runtime.mjs",
    "recovery-worker.mjs": "examples/keep-it-cold/practice/recovery-worker.mjs",
    "shared-mounts.mjs": "examples/keep-it-cold/practice/shared-mounts.mjs",
    "serial-display.mjs": "examples/keep-it-cold/practice/serial-display.mjs",
    "xterm.mjs": "node_modules/@xterm/xterm/lib/xterm.mjs",
    "xterm.css": "node_modules/@xterm/xterm/css/xterm.css",
    "xterm-fit.mjs": "node_modules/@xterm/addon-fit/lib/addon-fit.mjs",
    "xterm.LICENSE.txt": "node_modules/@xterm/xterm/LICENSE",
    "xterm-fit.LICENSE.txt": "node_modules/@xterm/addon-fit/LICENSE",
  })) {
    terminalModules.set(name, readFileSync(join(root, path)));
  }
  const workspace = consoleDirectory ? readWorkspaceConsole(consoleDirectory) : undefined;
  const release = withPracticeLauncher(pack, terminalModules, workspace);
  stageVerifiedKeepItCold(destination, release, arm64);
  rmSync(join(destination, "sources"), { recursive: true, force: true });
  const overlay = workspace?.find(([name]) => name === "console-integration-source.tar.gz")?.[1];
  writePracticeSources(
    join(destination, "sources"),
    sources,
    overlay
      ? { id: release.id, sha256: createHash("sha256").update(overlay).digest("hex") }
      : undefined,
    {
      arm64: arm64 !== undefined,
      licenses: licenseLinks(
        `../practice/${release.id}/`,
        release.entries.map(([name]) => name),
      ),
    },
  );
  if (arm64) stageArm64PagesRelease(destination, arm64);
}

function stampKeepItColdPages() {
  const pagesInput = process.env.KEEP_IT_COLD_PAGES_INPUT;
  const arm64Directory = process.env.KEEP_IT_COLD_PAGES_ARM64_INPUT;
  const arm64Pin = process.env.KEEP_IT_COLD_PAGES_ARM64_SHA256;
  if ((arm64Directory || arm64Pin) && (!arm64Directory || !arm64Pin || !pagesInput)) {
    throw new Error(
      "Keep It Cold ARM64 needs both the separately pinned pack and the fallback pack",
    );
  }
  const arm64 =
    arm64Directory && arm64Pin ? readArm64PagesRelease(arm64Directory, arm64Pin) : undefined;
  const headersPath = join(landing, "_headers");
  let nextHeaders: string | undefined;
  if (arm64) {
    const existing = existsSync(headersPath) ? readFileSync(headersPath, "utf8") : "";
    nextHeaders = addArm64IsolationHeaders(existing);
  }
  if (pagesInput) {
    const packDirectory = join(pagesInput, "release");
    if (!existsSync(packDirectory)) {
      throw new Error("Keep It Cold Pages practice archive is missing");
    }
    stageKeepItColdProduction(
      join(landing, "keep-it-cold"),
      packDirectory,
      join(pagesInput, "release-sources"),
      join(pagesInput, "console-workspace"),
      arm64,
    );
  } else {
    stageKeepItColdProduction(join(landing, "keep-it-cold"));
  }
  if (nextHeaders !== undefined) writeFileSync(headersPath, nextHeaders);
}

if (import.meta.main) stampKeepItColdPages();
