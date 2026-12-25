import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, relative, resolve } from "node:path";
import { build, type Metafile, type Plugin } from "esbuild";
import { retainedCatalogSnapshots, selectedCatalogRoots } from "../problem-pack/catalog-read";
import { licenseTexts } from "../release/executable-notices";
import { assertHostingModule, hostBrowserProblemPaths } from "./browser-metadata";
import { reviewedCoordinationPaths } from "./coordination-catalog";

/** A panel is written by the author of a problem, so its module and its place are only known here. */
interface PanelSource {
  /** The problem and the path that its public catalog entry names, which includes the edition. */
  readonly key: string;
  readonly name: string;
  readonly file: string;
}

interface PanelAsset {
  readonly script: string;
  readonly style?: string;
}

/** What `/problem-assets.json` says. `rust/crates/portal/src/assets.rs` reads it. */
export interface ProblemAssets {
  readonly panels: Record<string, PanelAsset>;
  readonly diagrams: Record<string, { readonly ja: string; readonly en?: string }>;
}

/** Every reviewed panel, in every edition that an event may still be pinned to. */
export function panelSources(
  editions: readonly { readonly digest: string; readonly problemRoot: string }[],
): PanelSource[] {
  return editions.flatMap(({ digest, problemRoot }) =>
    reviewedCoordinationPaths.flatMap((path) => {
      const directory = join(problemRoot, path);
      if (!existsSync(join(directory, "metadata.json"))) return [];
      const metadata = JSON.parse(readFileSync(join(directory, "metadata.json"), "utf8")) as {
        dashboard?: { slots?: Record<string, string> };
      };
      return Object.entries(metadata.dashboard?.slots ?? {}).map(([slot, file]) => ({
        key: join(basename(path), file.replace(/^portal\//u, ["portal", digest, ""].join("/"))),
        name: `${basename(path)}-${slot}`,
        file: join(directory, file),
      }));
    }),
  );
}

const entry = "tenkacloud-panel:";

/** Gives each panel an entry that puts it on the page, all of them with the same React. */
function panelEntries(repositoryRoot: string, sources: readonly PanelSource[]): Plugin {
  const host = join(repositoryRoot, "rust/crates/portal/js/panel.js");
  return {
    name: "tenkacloud-panels",
    setup(build) {
      build.onResolve({ filter: new RegExp(`^${entry}`) }, ({ path }) => ({
        path: path.slice(entry.length),
        namespace: "panel",
      }));
      build.onLoad({ filter: /.*/, namespace: "panel" }, ({ path }) => ({
        contents: `import Panel from ${JSON.stringify(sources[Number(path)].file)};
import { mount } from ${JSON.stringify(host)};
export default (...rest) => mount(Panel, ...rest);`,
        resolveDir: repositoryRoot,
      }));
      build.onResolve({ filter: /^react(-dom)?(\/|$)/ }, ({ path, kind, pluginData }) =>
        pluginData === entry
          ? null
          : build.resolve(path, { kind, resolveDir: repositoryRoot, pluginData: entry }),
      );
    },
  };
}

/** The packages behind the panels. Whoever passes the executable on has to name them as well. */
function writeLicenses(repositoryRoot: string, output: string, metafile: Metafile): void {
  const directories = Object.keys(metafile.inputs).flatMap(
    (input) => /^(?:.*\/)?node_modules\/(?:@[^/]+\/)?[^/]+/u.exec(input)?.[0] ?? [],
  );
  const names = [...new Set(directories)].sort((left, right) => left.localeCompare(right));
  const packages = names.map((name) => {
    const directory = resolve(repositoryRoot, name);
    const about = JSON.parse(readFileSync(join(directory, "package.json"), "utf8")) as {
      name: string;
      version: string;
      license?: string;
    };
    return {
      name: about.name,
      version: about.version,
      identifier: about.license,
      text: licenseTexts(directory).join("\n\n"),
    };
  });
  writeFileSync(join(output, "third-party-licenses.json"), JSON.stringify(packages, null, 2));
}

/** Panels are the only code of a problem that a browser gets, and only what was reviewed. */
function assertReviewed(repositoryRoot: string, metafile: Metafile): void {
  for (const input of Object.keys(metafile.inputs)) {
    if (!input.startsWith("panel:")) assertHostingModule(resolve(repositoryRoot, input));
  }
}

export async function buildPanels(
  repositoryRoot: string,
  output: string,
  sources: readonly PanelSource[],
): Promise<Record<string, PanelAsset>> {
  const { metafile } = await build({
    absWorkingDir: repositoryRoot,
    entryPoints: sources.map(({ name }, index) => ({ in: `${entry}${index}`, out: name })),
    outdir: join(output, "assets/panels"),
    entryNames: "[name]-[hash]",
    chunkNames: "[name]-[hash]",
    assetNames: "[name]-[hash]",
    bundle: true,
    splitting: true,
    format: "esm",
    minify: true,
    jsx: "automatic",
    target: "es2023",
    define: { "process.env.NODE_ENV": '"production"' },
    legalComments: "none",
    logLevel: "warning",
    metafile: true,
    plugins: [panelEntries(repositoryRoot, sources)],
  });
  assertReviewed(repositoryRoot, metafile);
  writeLicenses(repositoryRoot, output, metafile);
  const address = (file: string) =>
    `/${relative(output, resolve(repositoryRoot, file)).replaceAll("\\", "/")}`;
  const panels: Record<string, PanelAsset> = {};
  for (const [file, { entryPoint, cssBundle }] of Object.entries(metafile.outputs)) {
    if (!entryPoint?.startsWith("panel:")) continue;
    panels[sources[Number(entryPoint.slice("panel:".length))].key] = {
      script: address(file),
      ...(cssBundle ? { style: address(cssBundle) } : {}),
    };
  }
  return panels;
}

function copyDiagrams(
  output: string,
  roots: readonly string[],
  paths: readonly string[],
): ProblemAssets["diagrams"] {
  mkdirSync(join(output, "assets/diagrams"), { recursive: true });
  const copy = (id: string, file: string): string | undefined => {
    if (!existsSync(file)) return undefined;
    const content = readFileSync(file);
    const digest = createHash("sha256").update(content).digest("hex").slice(0, 16);
    writeFileSync(join(output, `assets/diagrams/${id}-${digest}.svg`), content);
    return `/assets/diagrams/${id}-${digest}.svg`;
  };
  const diagrams: Record<string, { ja: string; en?: string }> = {};
  for (const path of paths) {
    for (const root of roots) {
      const id = basename(path);
      const ja = copy(id, join(root, path, "diagram.svg"));
      const en = copy(id, join(root, path, "diagram.en.svg"));
      if (ja) diagrams[id] = { ja, ...(en ? { en } : {}) };
    }
  }
  return diagrams;
}

/** Adds to the participants' page what problems bring along: their panels and diagrams. */
export async function buildProblemAssets(repositoryRoot: string, output: string): Promise<void> {
  const editions = retainedCatalogSnapshots(repositoryRoot).map(({ revision, problemRoot }) => ({
    digest: revision.digest,
    problemRoot,
  }));
  const assets: ProblemAssets = {
    panels: await buildPanels(repositoryRoot, output, panelSources(editions)),
    diagrams: copyDiagrams(
      output,
      selectedCatalogRoots(repositoryRoot),
      hostBrowserProblemPaths(repositoryRoot),
    ),
  };
  writeFileSync(join(output, "problem-assets.json"), JSON.stringify(assets));
}
