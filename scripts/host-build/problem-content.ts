import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { reviewedCoordinationPaths } from "./coordination-catalog";

const reviewedNonDockerPaths = [
  "challenges/hello-world",
  ...reviewedCoordinationPaths,
  "battles/hello-world-battle",
  "challenges/kintone-aruaru",
] as const;

/** Whether teams solve the problem on their own; not proof that Docker can execute it. */
function dockerChallenge(raw: Record<string, unknown>): boolean {
  const runtime = raw.runtime as Record<string, unknown> | undefined;
  const scoring = raw.scoring as Record<string, unknown> | undefined;
  return (
    runtime?.provider === "docker" &&
    runtime.engine === "compose" &&
    (scoring?.kind === "verify" || scoring?.kind === "multi-verify")
  );
}

function dockerProblemPaths(root: string, category: string): string[] {
  const paths: string[] = [];
  if (!existsSync(join(root, "problems", category))) return paths;
  for (const entry of readdirSync(join(root, "problems", category), { withFileTypes: true })) {
    if (!entry.isDirectory() || !/^[a-z0-9][a-z0-9-]*$/u.test(entry.name)) continue;
    const raw = JSON.parse(
      readFileSync(join(root, "problems", category, entry.name, "metadata.json"), "utf8"),
    ) as Record<string, unknown>;
    if (!dockerChallenge(raw)) continue;
    if (raw.id !== entry.name)
      throw new Error(`Problem identity mismatch: ${category}/${entry.name}`);
    paths.push(`${category}/${entry.name}`);
  }
  return paths;
}

/** The problems that the host offers, and whose diagrams a browser may therefore get. */
export function offeredProblemPaths(root: string): readonly string[] {
  const paths = [
    ...reviewedNonDockerPaths.filter((path) =>
      existsSync(join(root, "problems", path, "metadata.json")),
    ),
    ...dockerProblemPaths(root, "challenges"),
    ...dockerProblemPaths(root, "battles"),
  ];
  return [...new Set(paths)].sort((left, right) => left.localeCompare(right));
}

const reviewedModules = [
  /^(?:ac26-)?crypto-battle\/(?:portal\/[^/]+\.(?:tsx?|css)|game\/src\/[^/]+\.ts)$/u,
  /^pi-siege\/portal\/(?:StatusPanel\.tsx|content(?:\.en)?\.ts|localize\.ts|style\.css)$/u,
  /^(?:session-defense|tenant-boundary-duel)\/portal\/(?:StatusPanel\.tsx|style\.css)$/u,
  /^forensic-casebook\/portal\/(?:StatusPanel\.tsx|styles\.ts)$/u,
];

/**
 * Refuses a module of a problem that nobody reviewed for the browser. The bundler reports every
 * module it took, so an import that an author adds to a panel later is found here too.
 */
export function assertReviewedModule(file: string): void {
  const path = file.replaceAll("\\", "/");
  if (!/(?:^|\/)(?:problems|catalog-store|pack-store)\//u.test(path)) return;
  const [, module = ""] =
    /(?:^|\/)(?:problems|snapshots\/[a-f0-9]{64}(?:\/.+?)??)\/battles\/(.+)$/u.exec(path) ?? [];
  if (/^(?:ac26-)?crypto-battle\/game\/src\/(?:reducer|fixtures|prng|secret|seed)/u.test(module))
    throw new Error(`Server-only game code entered the browser: ${file}`);
  if (!reviewedModules.some((reviewed) => reviewed.test(module)))
    throw new Error(`Unreviewed problem content entered the browser: ${file}`);
}
