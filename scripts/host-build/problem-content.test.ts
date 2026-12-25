import { expect, test } from "bun:test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { reviewedCoordinationPaths } from "./coordination-catalog";
import { assertReviewedModule, offeredProblemPaths } from "./problem-content";

const root = resolve(import.meta.dir, "../..");

/** Reads problems/ directly, so that what the build finds is compared with what is there. */
function dockerProblemPaths(): string[] {
  return ["challenges", "battles"]
    .flatMap((category) =>
      readdirSync(join(root, "problems", category), { withFileTypes: true })
        .filter((entry) => entry.isDirectory())
        .map((entry) => `${category}/${entry.name}`),
    )
    .filter((path) => {
      const file = join(root, "problems", path, "metadata.json");
      return (
        existsSync(file) && JSON.parse(readFileSync(file, "utf8")).runtime?.provider === "docker"
      );
    });
}

test("every selectable Docker exercise and every reviewed Battle is offered", () => {
  const docker = dockerProblemPaths();
  expect(docker.length).toBeGreaterThan(0);
  expect(offeredProblemPaths(root)).toEqual(
    [
      ...docker,
      // The catalog of CI has all of these; one that an organizer selected may lack some.
      ...[
        "challenges/hello-world",
        "battles/hello-world-battle",
        "challenges/kintone-aruaru",
        ...reviewedCoordinationPaths,
      ].filter((path) => existsSync(join(root, "problems", path, "metadata.json"))),
    ].sort((left, right) => left.localeCompare(right)),
  );
});

const reviewed: Record<string, readonly string[]> = {
  "crypto-battle": ["portal/StatusPanel.tsx", "portal/style.css", "game/src/ladder.ts"],
  "forensic-casebook": ["portal/StatusPanel.tsx", "portal/styles.ts"],
  "pi-siege": ["StatusPanel.tsx", "content.ts", "content.en.ts", "localize.ts", "style.css"].map(
    (file) => `portal/${file}`,
  ),
  "session-defense": ["portal/StatusPanel.tsx", "portal/style.css"],
  "tenant-boundary-duel": ["portal/StatusPanel.tsx", "portal/style.css"],
};
const places = [
  "problems/battles",
  "/repo/problems/battles",
  `.tenkacloud/catalog-store/snapshots/${"a".repeat(64)}/content/battles`,
  `.tenkacloud/catalog-store/snapshots/${"a".repeat(64)}/battles`,
];

test("the reviewed panels may enter a browser from every edition", () => {
  for (const place of places)
    for (const [id, files] of Object.entries(reviewed))
      for (const file of files)
        expect(() => assertReviewedModule(`${place}/${id}/${file}`)).not.toThrow();
  expect(() => assertReviewedModule("node_modules/react/index.js")).not.toThrow();
});

test("the server side of a Battle never enters a browser", () => {
  for (const place of places) {
    expect(() => assertReviewedModule(`${place}/crypto-battle/game/src/secret.ts`)).toThrow(
      "Server-only game code",
    );
    for (const id of Object.keys(reviewed))
      for (const file of [
        "metadata.json",
        "game/index.ts",
        "coordination/plugin.ts",
        "dev/server.ts",
        "tests/game.test.ts",
        "README.md",
        "portal/private/answers.ts",
      ])
        expect(() => assertReviewedModule(`${place}/${id}/${file}`)).toThrow(
          "Unreviewed problem content",
        );
  }
});

test("nothing of an unreviewed problem or of an installed pack enters a browser", () => {
  for (const file of [
    "problems/battles/unreviewed-battle/portal/StatusPanel.tsx",
    "problems/battles/hello-world-battle/template.yaml",
    "problems/battles/unreviewed-battle/battles/crypto-battle/portal/StatusPanel.tsx",
    `${places[3]}/unreviewed-battle/battles/crypto-battle/portal/StatusPanel.tsx`,
    "problems/challenges/sqli-demo/local/server.py",
    "problems/challenges/hello-world/template.yaml",
    ".tenkacloud/pack-store/battles/crypto-battle/portal/StatusPanel.tsx",
  ])
    expect(() => assertReviewedModule(file)).toThrow("Unreviewed problem content");
});
