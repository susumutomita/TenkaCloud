import { describe, expect, it, test } from "bun:test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import sections from "../../docs/site/sections.json";

/** The manuals in `docs/site`, which the web site shows below `/docs/`. */
const DOCS = join(import.meta.dir, "../../docs/site");
const LANGUAGES = { en: "page.mdx", ja: "page.ja.mdx" } as const;
const slugs = sections.flatMap(({ pages }) => pages);
const read = (slug: string, file: string) => readFileSync(join(DOCS, slug, file), "utf8");
const both = (slug: string) => Object.values(LANGUAGES).map((file) => read(slug, file));

test("every manual is listed once, in both languages, with the same sections", () => {
  const found = readdirSync(DOCS, { recursive: true, encoding: "utf8" })
    .filter((path) => path.endsWith("/page.mdx"))
    .map((path) => path.slice(0, -"/page.mdx".length));
  expect([...slugs].sort()).toEqual(found.sort());
  for (const slug of slugs) {
    const [en, ja] = both(slug).map((source) => {
      expect(source).toMatch(/^---\ntitle: ".+"\n---\n/);
      return [...source.matchAll(/ id="([^"]+)"/g)].map(([, id]) => id);
    });
    expect(ja, slug).toEqual(en);
  }
});

const ids = new Map(
  slugs.map((slug) => [
    slug,
    new Set([...read(slug, LANGUAGES.en).matchAll(/ id="([^"]+)"/g)].map(([, id]) => id)),
  ]),
);

/** Whether a link such as `/docs/manual/`, `/docs/assets/flow.svg` or `#stop` leads anywhere. */
function leadsSomewhere(link: string, from: string): boolean {
  const [path = "", section] = link.split("#", 2);
  if (path.startsWith("/docs/assets/")) return existsSync(join(DOCS, path.slice("/docs/".length)));
  if (path === "/docs/") return true;
  const page = ids.get(path === "" ? from : path.replace(/^\/docs\/|\/$/g, ""));
  return page !== undefined && (section === undefined || page.has(section));
}

test("links between the manuals lead to a page, a section or a picture that exists", () => {
  const links = slugs.flatMap((slug) =>
    both(slug).flatMap((source) =>
      [...source.matchAll(/\]\(((?:\/docs\/|#)[^)]*)\)/g)].map(([, link = ""]) => ({ slug, link })),
    ),
  );
  expect(links.length).toBeGreaterThan(100);
  expect(links.filter(({ slug, link }) => !leadsSomewhere(link, slug))).toEqual([]);
});

describe("what the manuals have to say", () => {
  it("should describe current cloud support without retired setup commands", () => {
    const [en, ja] = both("manual/organizer");
    expect(en).toContain("has not been established");
    expect(en).toContain("has not been rehearsed");
    expect(en).toContain("Use an account of its own");
    expect(en).toContain("Teardown before you remove the service");
    expect(en).toContain("leaves the database");
    expect(ja).toContain("リハーサルは行っていません");
    expect(ja).toContain("専用のアカウントを使ってください");
    expect(ja).toContain("サービスを撤去する前に大会の Teardown");
    expect(ja).toContain("データベースを残します");
    for (const source of [en, ja]) {
      for (const part of ["Cloudflare Workers", "Turso", "ExternalId"])
        expect(source).toContain(part);
      for (const retired of ["Lambda", "DynamoDB", "Cognito", "CDKToolkit", "make destroy"])
        expect(source).not.toContain(retired);
    }
  });

  it("should give the organizer the commands and the limits of a local host", () => {
    for (const source of both("manual/organizer"))
      for (const detail of [
        "make local",
        "make down",
        "tenkacloud cloud deploy",
        "tenkacloud cloud export",
        "tenkacloud cloud remove",
        "/docs/operate/deploy-paths/#previous-aws-hosting",
        "512",
        "4096",
        "Start / resume",
        "Stop (keep data)",
        "RAM",
        "--max-active-per-team",
        "--max-active-environments",
        "--container-memory-mib",
      ])
        expect(source).toContain(detail);
  });

  it("should tell participants what survives a stop and what was really rehearsed", () => {
    const [en, ja] = both("manual/participant");
    for (const source of [en, ja]) {
      for (const detail of ["make local", "make down", "Stop (keep data)", "RAM", "PostgreSQL"])
        expect(source).toContain(detail);
      expect(source).not.toMatch(/wordpress|make host/i);
    }
    expect(en).toContain("does not automatically evict or reset");
    expect(en).toContain("real Docker/browser rehearsal");
    expect(en).toContain("does not verify the current declared terminal");
    expect(ja).toContain("自動退避や初期化は行いません");
    expect(ja).toContain("実 Docker とブラウザ");
    expect(ja).toContain("全問題を通して確認したわけではありません");
  });

  it("should show authors when a problem is ready", () => {
    const [en, ja] = both("manual/problem-author");
    expect(en).toContain("/docs/assets/problem-author-flow.en.svg");
    expect(ja).toContain("/docs/assets/problem-author-flow.ja.svg");
    for (const source of [en, ja]) {
      expect(source).toContain("Not run");
      expect(source).toContain("tenkacloud pack validate");
    }
  });

  it("should keep both ways to start explicit about safe shutdown, keys and Docker", () => {
    for (const source of both("getting-started")) {
      for (const command of ["make local", "make down", "make local-clear"])
        expect(source).toContain(command);
      expect(source).toMatch(/preserv|保持/);
      expect(source).toMatch(
        /Docker\/Compose exercises are local-only|Docker \/ Compose 問題はローカル開催専用/,
      );
      expect(source).toMatch(
        /real AWS accounts has not been rehearsed|実 AWS アカウントでのリハーサルは行っていません/,
      );
      expect(source).toMatch(/Back up the key file|鍵のファイルを、必ずバックアップ/);
      expect(source).toMatch(/nothing is migrated|データは移行しません/);
    }
  });

  it("should require Tailscale 1.104.4 and disabled SSH forwarding for remote participation", () => {
    for (const source of both("getting-started"))
      for (const detail of [
        'id="tailscale-client-security"',
        "1.104.4",
        "TS_SSH_DISABLE_FORWARDING=1",
        "TS-2026-014",
        "autogroup:shared",
        "headscale",
        "tailscale version --daemon",
      ])
        expect(source).toContain(detail);
    for (const source of both("operate/use-existing-pack")) {
      expect(source).toContain("1.104.4");
      expect(source).toContain("#tailscale-first-connection");
    }
  });

  it("should lead from every page about packs to the contract of a catalog source", () => {
    for (const slug of [
      "concepts/problem-packs",
      "manual/problem-author",
      "reference/cli",
      "reference/security-provenance",
      "tutorials/first-pack",
    ])
      for (const source of both(slug)) expect(source).toContain("/docs/operate/use-existing-pack/");
    for (const source of both("operate/use-existing-pack"))
      for (const detail of [
        'id="catalog-source-schema"',
        "rust/crates/catalog/src/source.rs",
        ".tenkacloud/catalog-store",
        "make catalog-download",
        "../../private-event-problems",
      ])
        expect(source).toContain(detail);
  });
});
