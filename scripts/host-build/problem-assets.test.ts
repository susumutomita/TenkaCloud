import { afterEach, expect, test } from "bun:test";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { buildPanels, panelSources } from "./problem-assets";

const repositoryRoot = resolve(import.meta.dir, "../..");
const temporary: string[] = [];

afterEach(() => {
  for (const directory of temporary.splice(0)) rmSync(directory, { recursive: true, force: true });
});

function directoryWith(files: Record<string, string>): string {
  const directory = mkdtempSync(join(tmpdir(), "problem-assets-"));
  temporary.push(directory);
  for (const [name, content] of Object.entries(files)) {
    mkdirSync(dirname(join(directory, name)), { recursive: true });
    writeFileSync(join(directory, name), content);
  }
  return directory;
}

const battle = "problems/battles/crypto-battle";

/** One edition of a catalog whose panel takes a rule of its game along. */
function edition(rule: string, digest = "d".repeat(64)) {
  const root = directoryWith({
    [`${battle}/metadata.json`]: JSON.stringify({
      id: "crypto-battle",
      dashboard: { slots: { "main-panel": "portal/StatusPanel.tsx" } },
    }),
    [`${battle}/portal/StatusPanel.tsx`]: `import { useState } from "react";
import { rule } from "../game/src/${rule}";
import "./style.css";
export default function StatusPanel() {
  const [text] = useState(rule);
  return <p className="rule">{text}</p>;
}`,
    [`${battle}/portal/style.css`]: ".rule { color: red; }",
    [`${battle}/game/src/${rule}.ts`]: 'export const rule = "first rule";',
  });
  return { root, digest, problemRoot: join(root, "problems") };
}

test("a panel is found under the name that the public catalog gives it", async () => {
  const { digest, problemRoot } = edition("rules");
  const sources = panelSources([{ digest, problemRoot }]);
  const key = `crypto-battle/portal/${digest}/StatusPanel.tsx`;
  expect(sources.map((source) => source.key)).toEqual([key]);

  const output = directoryWith({});
  const panels = await buildPanels(repositoryRoot, output, sources);
  const { script, style } = panels[key];
  expect(script).toMatch(/^\/assets\/panels\/crypto-battle-main-panel-[A-Z0-9]+\.js$/u);
  expect(readFileSync(join(output, String(style)), "utf8")).toContain(".rule{color:red}");
  // What a browser gets carries the licenses of the packages in it.
  const licenses = JSON.parse(readFileSync(join(output, "third-party-licenses.json"), "utf8")) as {
    name: string;
    text: string;
  }[];
  expect(licenses.map(({ name }) => name)).toEqual(["react", "react-dom", "scheduler"]);
  for (const { text } of licenses) expect(text).toContain("MIT License");
});

test("a change anywhere below a panel changes its address", async () => {
  const { root, digest, problemRoot } = edition("rules");
  const sources = panelSources([{ digest, problemRoot }]);
  const build = async () => {
    const panels = await buildPanels(repositoryRoot, directoryWith({}), sources);
    return panels[sources[0].key].script;
  };
  const before = await build();
  expect(await build()).toBe(before);
  writeFileSync(join(root, battle, "game/src/rules.ts"), 'export const rule = "second rule";');
  expect(await build()).not.toBe(before);
});

test("panels of all editions share one React", async () => {
  const editions = [edition("rules", "a".repeat(64)), edition("rules", "b".repeat(64))];
  const output = directoryWith({});
  await buildPanels(repositoryRoot, output, panelSources(editions));
  const files = readdirSync(join(output, "assets/panels")).filter((name) => name.endsWith(".js"));
  const withReact = files.filter((name) =>
    readFileSync(join(output, "assets/panels", name), "utf8").includes(
      "react.transitional.element",
    ),
  );
  expect(withReact).toHaveLength(1);
});

test("the rules that only the host may know never reach a browser", async () => {
  const { digest, problemRoot } = edition("reducer");
  const output = directoryWith({});
  await expect(
    buildPanels(repositoryRoot, output, panelSources([{ digest, problemRoot }])),
  ).rejects.toThrow("Server-only game code entered the browser");
  expect(existsSync(join(output, "third-party-licenses.json"))).toBe(false);
});
