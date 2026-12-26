import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { selectedCatalogRoots } from "../catalog-read";

/** The IDs of the problems that a host or a build of this selection offers. */
export function selectedProblemIds(root: string): string[] {
  return selectedCatalogRoots(root)
    .flatMap((directory) =>
      readdirSync(directory, { withFileTypes: true })
        .filter((entry) => ["challenges", "battles"].includes(entry.name) && entry.isDirectory())
        .flatMap((category) =>
          readdirSync(join(directory, category.name)).map(
            (name) =>
              JSON.parse(
                readFileSync(join(directory, category.name, name, "metadata.json"), "utf8"),
              ).id as string,
          ),
        ),
    )
    .sort((left, right) => left.localeCompare(right));
}
