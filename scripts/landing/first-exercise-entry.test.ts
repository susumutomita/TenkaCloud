import { describe, expect, it } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { JSDOM } from "jsdom";

const landing = join(import.meta.dir, "../../landing");
const read = (path: string) => readFileSync(join(landing, path), "utf8");
const PAGES = { ja: "index.html", en: "index.en.html" } as const;

describe("the landing page's way into the first exercise", () => {
  for (const locale of ["ja", "en"] as const) {
    const { document } = new JSDOM(read(PAGES[locale])).window;

    it(`${locale} leads every exercise link to the playable page in the same language`, () => {
      const links = [...document.querySelectorAll('[data-cta="first-exercise"]')];
      expect(links.length).toBeGreaterThan(2);
      for (const link of links)
        expect(link.getAttribute("href")).toBe(
          locale === "ja" ? "./stop-the-leak/?lang=ja" : "./stop-the-leak/en/",
        );
      expect(existsSync(join(landing, "stop-the-leak/index.html"))).toBe(true);
      expect(read("stop-the-leak/app.js")).toContain("#environments");
      expect(document.getElementById("environments")).not.toBeNull();
    });

    it(`${locale} offers the short silent recording and real before and after screens`, () => {
      const video = document.querySelector(`#first-exercise video.only-${locale}`);
      expect(video?.hasAttribute("controls")).toBe(true);
      expect(video?.hasAttribute("playsinline")).toBe(true);
      expect(video?.querySelector("source")?.getAttribute("src")).toStartWith(
        `/videos/lp/stop-the-leak.${locale}.mp4?v=`,
      );
      const images = [...document.querySelectorAll(`.hero img.only-${locale}`)].map((image) =>
        image.getAttribute("src"),
      );
      expect(images).toEqual([
        `./assets/stop-the-leak/leak.${locale}.jpg`,
        `./assets/stop-the-leak/fixed.${locale}.jpg`,
      ]);
      for (const path of [...images, video?.getAttribute("poster")])
        expect(existsSync(join(landing, path ?? "missing"))).toBe(true);
      expect(document.getElementById("first-exercise")?.textContent).toMatch(
        locale === "ja"
          ? /人が解くのにかかる時間を示すものではありません/
          : /does not show how long a person needs/,
      );
      expect(document.getElementById("first-exercise")?.textContent).toMatch(
        locale === "ja"
          ? /すでに見られた情報は取り戻せません/
          : /already seen cannot be taken back/,
      );
    });

    it(`${locale} separates needs, cost and checked scope of the browser, Simulator and AWS`, () => {
      const section = document.getElementById("environments");
      const columns = [...(section?.querySelectorAll(".platform-environment") ?? [])];
      expect(columns.map((column) => column.querySelectorAll("dt").length)).toEqual([5, 5, 5]);
      const [browser, simulator, aws] = columns.map((column) => column.textContent);
      expect(browser).toMatch(locale === "ja" ? /タブの中のプログラム/ : /inside the open tab/);
      expect(simulator).toMatch(locale === "ja" ? /開発中/ : /in development/);
      expect(aws).toMatch(locale === "ja" ? /利用料がかかります/ : /AWS charges/);
      expect(section?.textContent).toMatch(
        locale === "ja" ? /まだ提供していません/ : /not offered/,
      );
      expect(section?.textContent).not.toMatch(/完全無料|completely free/iu);
    });
  }

  it("shows each recording and screen only on the page of its language", () => {
    expect(read("styles/platform.css")).toContain(
      ":root:lang(en) .only-ja, :root:lang(ja) .only-en { display: none !important; }",
    );
  });

  it("keeps a recording record that matches the published files", () => {
    const record = read("stop-the-leak/recorded-demo.md");
    for (const locale of ["ja", "en", "es"]) {
      const video = readFileSync(join(landing, `videos/lp/stop-the-leak.${locale}.mp4`));
      expect(record).toContain(createHash("sha256").update(video).digest("hex"));
      expect(video.length).toBeLessThan(2_000_000);
    }
  });
});
