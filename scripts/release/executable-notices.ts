import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { z } from "zod";

/** Something by others that the executable contains. */
export interface Component {
  name: string;
  /** What the component says about its license; an SPDX expression in most cases. */
  license: string;
  /** Where it comes from and who wrote it, for components that ship no license text. */
  origin: string;
  texts: string[];
}

const MetadataSchema = z.object({
  packages: z.array(
    z.object({
      id: z.string(),
      name: z.string(),
      version: z.string(),
      source: z.string().nullable(),
      license: z.string().nullable(),
      license_file: z.string().nullable(),
      authors: z.array(z.string()),
      repository: z.string().nullable(),
      manifest_path: z.string(),
    }),
  ),
  resolve: z.object({
    nodes: z.array(
      z.object({
        id: z.string(),
        deps: z.array(
          z.object({
            pkg: z.string(),
            dep_kinds: z.array(z.object({ kind: z.string().nullable() })),
          }),
        ),
      }),
    ),
  }),
});

const LICENSE_FILE =
  /^(un)?licen[cs]e|^copying|^copyright|^notice|^third-party-licen[cs]es|\.licen[cs]e\.txt$/iu;
const SOURCE_CODE = /\.(c|h|go|html|js|json|pl|py|rs|sh|toml|ts)$/iu;

/** The license files of a package, and of the sources by others that it carries. */
export function licenseTexts(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true, recursive: true })
    .filter((entry) => entry.isFile())
    .filter(({ name }) => LICENSE_FILE.test(name) && !SOURCE_CODE.test(name))
    .map(({ name, parentPath }) => join(parentPath, name))
    .sort((a, b) => a.localeCompare(b, "en"))
    .map((path) => readFileSync(path, "utf8"));
}

/** The crates by others that `roots` contain, from what `cargo metadata` prints. */
export function crates(metadata: unknown, roots: string[]): Component[] {
  const { packages, resolve } = MetadataSchema.parse(metadata);
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));
  const known = new Map(packages.map((each) => [each.id, each]));
  const open = roots.map((root) => {
    const found = packages.find((each) => each.name === root && each.source === null);
    if (!found) throw new Error(`The workspace has no package ${root}.`);
    return found.id;
  });
  const contained = new Set<string>();
  for (let id = open.pop(); id !== undefined; id = open.pop()) {
    if (contained.has(id)) continue;
    contained.add(id);
    // What only a build script or a test uses is not in the executable.
    const linked = nodes.get(id)?.deps.filter((dep) => dep.dep_kinds.some((d) => d.kind === null));
    open.push(...(linked ?? []).map((dep) => dep.pkg));
  }
  const byOthers = [...contained]
    .flatMap((id) => known.get(id) ?? [])
    .filter((each) => each.source);
  return byOthers.map((each) => {
    const license = each.license ?? each.license_file;
    if (!license) throw new Error(`${each.name} ${each.version} names no license.`);
    return {
      name: `${each.name} ${each.version}`,
      license,
      origin: [each.repository, ...each.authors].filter(Boolean).join(", "),
      texts: licenseTexts(dirname(each.manifest_path)),
    };
  });
}

const PackageSchema = z.object({ version: z.string(), license: z.string() });

const BundledSchema = z.array(
  z.object({
    name: z.string(),
    version: z.string(),
    identifier: z.string().nullish(),
    text: z.string().nullish(),
  }),
);

/** The npm packages in a built interface, from the list that host-build/licenses.ts writes. */
export function bundled(list: unknown): Component[] {
  return BundledSchema.parse(list).map((each) => {
    if (!each.identifier && !each.text)
      throw new Error(`${each.name} ${each.version} names no license.`);
    return {
      name: `${each.name} ${each.version}`,
      license: each.identifier ?? "see below",
      origin: `https://www.npmjs.com/package/${each.name}`,
      texts: each.text ? [each.text] : [],
    };
  });
}

/** What the interface has of npm packages without running any code of theirs: styles, a font, icons. */
export function styles(modules: string, names: string[]): Component[] {
  return names.map((name) => {
    const directory = join(modules, name);
    const about = PackageSchema.parse(
      JSON.parse(readFileSync(join(directory, "package.json"), "utf8")),
    );
    const texts = licenseTexts(directory);
    if (texts.length === 0) throw new Error(`${name} has no license text.`);
    return {
      name: `${name} ${about.version}`,
      license: about.license,
      origin: `https://www.npmjs.com/package/${name}`,
      texts,
    };
  });
}

/** Lists every component, and each license text once with the components that it belongs to. */
export function notices(components: Component[]): string {
  const unique = new Map(components.map((each) => [each.name, each]));
  const sorted = [...unique.values()].sort((a, b) => a.name.localeCompare(b.name, "en"));
  const owners = new Map<string, string[]>();
  for (const { name, texts } of sorted)
    for (const text of new Set(texts.map((each) => each.replaceAll("\r\n", "\n").trim())))
      owners.set(text, [...(owners.get(text) ?? []), name]);
  const line = "=".repeat(80);
  return [
    "TenkaCloud contains the software listed here, under the licenses that each names.",
    "The license texts that the components ship follow the list. Where one ships none, the list",
    "names its source and its authors.",
    "",
    ...sorted.map(({ name, license, origin, texts }) =>
      texts.length > 0 ? `${name}: ${license}` : `${name}: ${license} (${origin})`,
    ),
    ...[...owners].flatMap(([text, names]) => ["", line, ...names, line, "", text]),
    "",
  ].join("\n");
}
