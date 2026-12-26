import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { Metafile } from "esbuild";
import { licenseTexts } from "../release/executable-notices";

/** Names the packages in a bundle, because whoever passes the executable on has to do it too. */
export function writeLicenses(repositoryRoot: string, output: string, metafile: Metafile): void {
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
