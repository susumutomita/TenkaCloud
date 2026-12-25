import { describe, expect, it } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { practiceFiles, workspaceConsoleFiles } from "./keep-it-cold-practice";
import { stageKeepItCold, stageKeepItColdProduction } from "./stamp-asset-versions";

const root = join(import.meta.dir, "../..");
const read = (path: string) => readFileSync(join(root, path), "utf8");

function expectCurrentPracticeModules(directory: string) {
  for (const name of [
    "shared-practice.mjs",
    "serial-display.mjs",
    "console-mailbox.mjs",
    "parity.mjs",
    "recovery-runtime.mjs",
    "recovery-worker.mjs",
  ]) {
    expect(readFileSync(join(directory, name), "utf8")).toBe(
      readFileSync(join(import.meta.dir, "../../examples/keep-it-cold/practice", name), "utf8"),
    );
  }
}

describe("Keep It Cold practice build output", () => {
  function fixture(root: string) {
    const source = join(root, "pack");
    const hashes: Record<string, string> = {};
    for (const name of practiceFiles) {
      const path = join(source, name);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, name);
      hashes[name] = createHash("sha256").update(name).digest("hex");
    }
    writeFileSync(join(source, "manifest.json"), JSON.stringify(hashes));
    writeFileSync(join(source, "fixture-only.bin"), "must never ship");
    writeFileSync(join(source, "index.html"), "old standalone QA page");
    return source;
  }

  it("stages exactly the verified pack at the generated result URL", () => {
    const root = mkdtempSync(join(tmpdir(), "keep-it-cold-pack-"));
    try {
      const source = fixture(root);
      const destination = join(root, "destination");
      stageKeepItCold(destination, source);
      const config = readFileSync(join(destination, "practice-config.js"), "utf8");
      const prefix = "export const practiceHref = ";
      expect(config.startsWith(prefix)).toBe(true);
      const href: unknown = JSON.parse(config.trim().slice(prefix.length, -1));
      expect(href).toMatch(/^\.\/practice\/[0-9a-f]{20}\/$/);
      if (typeof href !== "string") throw new Error("missing practice destination");
      expect(existsSync(join(destination, href, "index.html"))).toBe(false);
      expect(readFileSync(join(destination, href, "shared-practice.mjs"), "utf8")).toBe(
        "shared-practice.mjs",
      );
      expect(readFileSync(join(destination, href, "python.wasm.gz"), "utf8")).toBe(
        "python.wasm.gz",
      );
      expect(existsSync(join(destination, href, "fixture-only.bin"))).toBe(false);
      expect(existsSync(join(destination, href, "manifest.json"))).toBe(false);
      stageKeepItCold(destination, join(root, "missing-pack"));
      expect(readFileSync(join(destination, "practice-config.js"), "utf8")).toContain(" = null;");
      expect(existsSync(join(destination, href, "shared-practice.mjs"))).toBe(false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  function expectServedLicenses(sources: string, page: string) {
    const links = [...page.matchAll(/<li><a href="(\.\.\/practice\/[^"]+)">/g)].map(
      (match) => match[1] ?? "",
    );
    expect(links.map((link) => link.split("/").slice(3).join("/"))).toEqual([
      "PYTHON-NOTICES.txt",
      "THIRD_PARTY_NOTICES.txt",
      "console-ui.css.LEGAL.txt",
      "console-ui.js.LEGAL.txt",
      "package/LICENSE-APACHE",
      "package/LICENSE-MIT",
      "xterm-fit.LICENSE.txt",
      "xterm.LICENSE.txt",
    ]);
    expect(links.filter((link) => !existsSync(join(sources, link)))).toEqual([]);
  }

  it("only publishes a runtime with staged, matching corresponding sources", () => {
    const root = mkdtempSync(join(tmpdir(), "keep-it-cold-release-"));
    try {
      const pack = fixture(root);
      const sources = join(root, "sources");
      const destination = join(root, "destination");
      expect(() => stageKeepItColdProduction(destination, pack, sources)).toThrow(/corresponding/);
      expect(existsSync(join(destination, "practice-config.js"))).toBe(false);

      mkdirSync(sources);
      const digest = (content: string) => createHash("sha256").update(content).digest("hex");
      const parts = ["first", "second"];
      for (const [index, part] of parts.entries()) {
        writeFileSync(join(sources, `corresponding-sources.part-0${index}`), part);
      }
      writeFileSync(
        join(sources, "SHA256SUMS.parts"),
        parts
          .map((part, index) => `${digest(part)}  corresponding-sources.part-0${index}\n`)
          .join(""),
      );
      const sourceHash = digest(parts.join(""));
      writeFileSync(
        join(sources, "SHA256SUMS.archive"),
        `${sourceHash}  corresponding-sources.tar.gz\n`,
      );
      const notice = `Corresponding sources: ../../sources/\nSource archive SHA-256: ${sourceHash}\n`;
      const manifestPath = join(pack, "manifest.json");
      const hashes: Record<string, string> = JSON.parse(readFileSync(manifestPath, "utf8"));
      hashes["THIRD_PARTY_NOTICES.txt"] = digest(notice);
      writeFileSync(join(pack, "THIRD_PARTY_NOTICES.txt"), notice);
      writeFileSync(manifestPath, JSON.stringify(hashes));

      writeFileSync(join(sources, "corresponding-sources.part-01"), "tampered");
      expect(() => stageKeepItColdProduction(destination, pack, sources)).toThrow(
        /checksum mismatch/,
      );
      expect(existsSync(join(destination, "practice-config.js"))).toBe(false);
      writeFileSync(join(sources, "corresponding-sources.part-01"), parts[1] ?? "");
      stageKeepItColdProduction(destination, pack, sources);
      expect(readFileSync(join(destination, "practice-config.js"), "utf8")).toContain(
        "./practice/",
      );
      const staged = readFileSync(join(destination, "practice-config.js"), "utf8");
      const candidate = /.\/practice\/[0-9a-f]{20}\//.exec(staged)?.[0];
      if (!candidate) throw new Error("missing production practice destination");
      expectCurrentPracticeModules(join(destination, candidate));
      for (const name of ["xterm.mjs", "xterm.css", "xterm-fit.mjs"]) {
        expect(readFileSync(join(destination, candidate, name)).length).toBeGreaterThan(100);
      }
      for (const name of ["xterm.LICENSE.txt", "xterm-fit.LICENSE.txt"]) {
        expect(readFileSync(join(destination, candidate, name), "utf8")).toContain("MIT");
      }
      expect(readFileSync(join(destination, candidate, "v86.wasm"), "utf8")).toBe("v86.wasm");
      const workspace = join(root, "console-workspace");
      const homeDestination = join(root, "with-home");
      mkdirSync(workspace);
      for (const name of workspaceConsoleFiles) {
        writeFileSync(join(workspace, name), `workspace:${name}`);
      }
      stageKeepItColdProduction(homeDestination, pack, sources, workspace);
      const homeConfig = readFileSync(join(homeDestination, "practice-config.js"), "utf8");
      const homePath = /.\/practice\/[0-9a-f]{20}\//.exec(homeConfig)?.[0] ?? "";
      expect(homePath).toMatch(/^\.\/practice\//);
      expect(homePath).not.toBe(candidate);
      for (const name of workspaceConsoleFiles) {
        expect(readFileSync(join(homeDestination, homePath, name), "utf8")).toBe(
          `workspace:${name}`,
        );
      }
      const apiReference = readFileSync(join(homeDestination, "api-reference.html"), "utf8");
      expect(apiReference).toContain("演習APIリファレンス");
      expect(apiReference).toContain("Practice API reference");
      const homeSources = readFileSync(join(homeDestination, "sources", "index.html"), "utf8");
      expect(homeSources).toContain("console-integration-source.tar.gz");
      expect(homeSources).toContain(digest("workspace:console-integration-source.tar.gz"));
      expectServedLicenses(join(homeDestination, "sources"), homeSources);
      rmSync(join(workspace, "console-ui.css.LEGAL.txt"));
      expect(() => stageKeepItColdProduction(homeDestination, pack, sources, workspace)).toThrow();
      expect(readFileSync(join(homeDestination, "practice-config.js"), "utf8")).toBe(homeConfig);
      expect(readFileSync(join(pack, "shared-practice.mjs"), "utf8")).toBe("shared-practice.mjs");
      writeFileSync(join(pack, "shared-practice.mjs"), "tampered in the pack");
      expect(() => stageKeepItColdProduction(destination, pack, sources)).toThrow(/integrity/);
      expect(readFileSync(join(destination, "practice-config.js"), "utf8")).toBe(staged);
      expect(readFileSync(join(destination, "sources", "index.html"), "utf8")).toContain("part-01");
      expect(
        readFileSync(join(destination, "sources", "corresponding-sources.part-01"), "utf8"),
      ).toBe("second");
      stageKeepItColdProduction(destination, join(root, "absent"), sources);
      expect(existsSync(join(destination, "sources"))).toBe(false);
      expect(readFileSync(join(destination, "practice-config.js"), "utf8")).toContain(" = null;");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("fails the build before linking a tampered or incomplete practice pack", () => {
    const root = mkdtempSync(join(tmpdir(), "keep-it-cold-badpack-"));
    try {
      const source = fixture(root);
      writeFileSync(join(source, "v86.wasm"), "wrong bytes");
      const destination = join(root, "destination");
      expect(() => stageKeepItCold(destination, source)).toThrow(/integrity/);
      expect(existsSync(join(destination, "practice-config.js"))).toBe(false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("should stage Keep It Cold and version its local dependencies", () => {
    const destination = mkdtempSync(join(tmpdir(), "keep-it-cold-pages-"));
    try {
      stageKeepItCold(destination);
      const html = readFileSync(join(destination, "index.html"), "utf8");
      expect(html).toContain("<h1>冷蔵庫をハッキングから守れ！</h1>");
      const version = html.match(/app\.js\?v=([a-f0-9]{10})/)?.[1];
      expect(version).toBeDefined();
      expect(html).toContain(`./style.css?v=${version}`);
      expect(html).toContain(`./brand.css?v=${version}`);
      expect(html).toContain(`./theme.css?v=${version}`);
      expect(readFileSync(join(destination, "brand.css"), "utf8")).toBe(
        read("packages/web-kit/src/brand/brand.css"),
      );
      const app = readFileSync(join(destination, "app.js"), "utf8");
      expect(app).toContain(`./engine.js?v=${version}`);
      expect(app).toContain(`./worker.js?v=${version}`);
      expect(existsSync(join(destination, "worker.js"))).toBe(true);
      expect(existsSync(join(destination, "README.md"))).toBe(false);
    } finally {
      rmSync(destination, { recursive: true, force: true });
    }
  });
});
