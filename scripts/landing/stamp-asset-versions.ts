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
import { writeExercisePages } from "./stop-the-leak-pages.mjs";

/**
 * landing の HTML が参照する `./styles/main.css?v=…` / `./app.js?v=…` の
 * キャッシュバスターを、参照先ファイルの内容ハッシュへ書き換える。
 *
 * 背景: 以前は日付の手動バスター (`?v=20260625-2`) で、CSS を変えても bump を
 * 忘れると CDN/ブラウザが古いアセットを返し続け、「HTML は新しいのに新クラスの
 * スタイルが無い」壊れ方をする (#2711 の hero カードで実際に発生)。内容ハッシュ
 * なら変更すれば必ず URL が変わり、変わらなければ同じ URL でキャッシュが効く。
 *
 * 実行タイミング: `bun run generate:landing-locales` 系と同じく手元で実行して
 * commit する (landing-seo.test.ts がハッシュ一致を機械検証する)。さらに
 * `build:pages` (Cloudflare Pages のビルド) でも最後に走るので、deploy 時にも
 * 必ず正しいハッシュが刻まれる。
 */

const root = join(import.meta.dir, "../..");
const landing = join(root, "landing");

export function assetVersion(content: string | Buffer): string {
  // Cache-buster fingerprint, not a security control: the digest only has to change when
  // the asset's bytes change, and it ends up in a `?v=` query string. Collision
  // resistance buys nothing here.

  return createHash("sha1").update(content).digest("hex").slice(0, 10);
}

/**
 * ハッシュを刻む対象。 HTML から `./<path>?v=…` で参照されるものを列挙する。
 * 新しいアセットを HTML に足したらここにも足す (= 足し忘れるとキャッシュ
 * バスターが効かず、 古い JS/CSS が配信され続ける)。
 */
export const STAMPED_ASSETS = [
  "styles/main.css",
  "app.js",
  "install-app.js",
  "styles/incident.css",
  "styles/platform.css",
  "incident-story.js",
  "platform-page.js",
  "platform-motion.js",
  "entry-scenes.js",
] as const;

export type AssetVersions = Record<string, string>;

/**
 * 差し替えても URL が変わらない動画。 本番ドメインの Cloudflare キャッシュは地域ごとに
 * 古い版を返し続けることがある (2026-11 の 60 秒動画の差し替えで、 新しいブラウザでも
 * 旧版が再生された)。 参照に内容ハッシュを `?v=` で刻み、 差し替えたら URL も変える。
 * パスは landing/ からの相対。
 */
export const STAMPED_MEDIA = [
  "videos/lp/tenkacloud-60s.mp4",
  "videos/lp/stop-the-leak.ja.mp4",
  "videos/lp/stop-the-leak.en.mp4",
  "assets/lp-motion/participant.mp4",
  "assets/lp-motion/organizer.mp4",
  "assets/lp-motion/game.mp4",
  "assets/lp-motion/simulator.mp4",
] as const;

/** STAMPED_MEDIA を参照する HTML (landing/ からの相対)。 参照を足したらここにも足す。 */
export const MEDIA_PAGES = [
  "index.html",
  "index.en.html",
  "ss-bootcamp4-2026-11/index.html",
] as const;

/**
 * `"/videos/…"`、 `"../videos/…"` のように引用符で囲まれた参照に、 現在の内容ハッシュを
 * 刻む。 古い `?v=` は置き換え、 まだ無ければ足す。
 */
export function stampMedia(html: string, versions: AssetVersions): string {
  return Object.entries(versions).reduce((stamped, [asset, version]) => {
    const escaped = asset.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const reference = new RegExp(`(["'])((?:\\.\\./)*/?${escaped})(?:\\?v=[a-f0-9]{10})?\\1`, "g");
    return stamped.replaceAll(reference, `$1$2?v=${version}$1`);
  }, html);
}

export function currentMediaVersions(): AssetVersions {
  return Object.fromEntries(
    STAMPED_MEDIA.map((asset) => [asset, assetVersion(readFileSync(join(landing, asset)))]),
  );
}

export function stampHtml(html: string, versions: AssetVersions): string {
  return Object.entries(versions).reduce((stamped, [asset, version]) => {
    const escaped = asset.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return stamped.replaceAll(new RegExp(`(\\./${escaped})\\?v=[^"]*`, "g"), `$1?v=${version}`);
  }, html);
}

export function currentVersions(): AssetVersions {
  return Object.fromEntries(
    STAMPED_ASSETS.map((asset) => [asset, assetVersion(readFileSync(join(landing, asset)))]),
  );
}

const GAME_REFERENCE = /(["'])(\.\/[^"'?\s]+\.(?:js|css))(?:\?v=[a-f0-9]{10})?\1/g;

export function cloudMasterVersion(files: Record<string, string>): string {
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

export function stampCloudMasterFile(
  source: string,
  name: string,
  files: Record<string, string>,
  version: string,
): string {
  return source.replace(GAME_REFERENCE, (match, quote: string, path: string) => {
    const target = posix.join(posix.dirname(name), path);
    return Object.hasOwn(files, target) ? `${quote}${path}?v=${version}${quote}` : match;
  });
}

export function cloudMasterFiles(directory: string): Record<string, string> {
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

function stampCloudMaster(directory: string) {
  const files = cloudMasterFiles(directory);
  const version = cloudMasterVersion(files);
  const targets = { ...files, "index.html": readFileSync(join(directory, "index.html"), "utf8") };
  for (const [name, before] of Object.entries(targets)) {
    const after = stampCloudMasterFile(before, name, files, version);
    if (after !== before) writeFileSync(join(directory, name), after);
  }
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
    ...cloudMasterFiles(source),
    "brand.css": readFileSync(join(root, "packages/web-kit/src/brand/brand.css"), "utf8"),
    "practice-config.js": practiceConfig,
  };
  const version = cloudMasterVersion(files);
  const targets = {
    ...files,
    "index.html": readFileSync(join(source, "index.html"), "utf8"),
    "api-reference.html": readFileSync(join(source, "api-reference.html"), "utf8"),
  };
  mkdirSync(destination, { recursive: true });
  for (const [name, content] of Object.entries(targets)) {
    const path = join(destination, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, stampCloudMasterFile(content, name, files, version));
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

function main() {
  // Version the entire module graph, not just its entry: cached dependencies can otherwise
  // mix incompatible releases. Normalize generated versions before hashing to stay idempotent.
  stampCloudMaster(join(landing, "cloud-master"));
  stampCloudMaster(join(landing, "mail-detective"));
  stampCloudMaster(join(landing, "work-dm"));
  stampCloudMaster(join(landing, "stop-the-leak"));
  writeExercisePages();
  stampCloudMaster(join(landing, "trace-lab"));
  stampKeepItColdPages();
  const mediaVersions = currentMediaVersions();
  for (const name of MEDIA_PAGES) {
    const path = join(landing, name);
    const before = readFileSync(path, "utf8");
    const after = stampMedia(before, mediaVersions);
    if (after !== before) {
      writeFileSync(path, after);
      console.log(`stamped ${name} (${JSON.stringify(mediaVersions)})`);
    }
  }
  const versions = {
    ...currentVersions(),
    ...Object.fromEntries(
      ["styles/pricing.css", "pricing-page.js"].map((name) => [
        name,
        assetVersion(readFileSync(join(landing, name))),
      ]),
    ),
  };
  const targets = readdirSync(landing).filter((name) => name.endsWith(".html"));
  for (const name of targets) {
    const path = join(landing, name);
    const before = readFileSync(path, "utf8");
    const after = stampHtml(before, versions);
    if (after !== before) {
      writeFileSync(path, after);
      console.log(`stamped ${name} (${JSON.stringify(versions)})`);
    }
  }
}

if (import.meta.main) main();
