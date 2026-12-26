import { afterAll, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { bundled, crates, licenseTexts, notices, styles } from "./executable-notices";

const root = mkdtempSync(join(tmpdir(), "tenkacloud-notices-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

function crate(name: string, files: Record<string, string>, own = false) {
  const directory = join(root, name);
  mkdirSync(join(directory, "vendored/c"), { recursive: true });
  for (const [file, text] of Object.entries(files)) writeFileSync(join(directory, file), text);
  return {
    id: name,
    name,
    version: "1.0.0",
    source: own ? null : "registry",
    license: "MIT",
    license_file: null,
    authors: [`${name}'s author`],
    repository: `https://example.com/${name}`,
    manifest_path: join(directory, "Cargo.toml"),
  };
}
const node = (id: string, ...deps: [string, string | null][]) => ({
  id,
  deps: deps.map(([pkg, kind]) => ({ pkg, dep_kinds: [{ kind }] })),
});

test("the crates in the executable are listed, but not what only builds or tests it", () => {
  const metadata = {
    packages: [
      crate("host", {}, true),
      crate("linked", { "LICENSE-MIT": "Linked." }),
      crate("below", { "vendored/c/COPYING": "Vendored." }),
      crate("builder", {}),
      crate("tester", {}),
    ],
    resolve: {
      nodes: [
        node("host", ["linked", null], ["builder", "build"], ["tester", "dev"]),
        node("linked", ["below", null]),
        node("below"),
        node("builder"),
        node("tester"),
      ],
    },
  };
  const found = crates(metadata, ["host"]);
  expect(found.map(({ name, texts }) => [name, texts]).sort()).toEqual([
    ["below 1.0.0", ["Vendored."]],
    ["linked 1.0.0", ["Linked."]],
  ]);
  expect(() => crates(metadata, ["other"])).toThrow("no package other");
  const [, first] = metadata.packages;
  if (first) Object.assign(first, { license: null });
  expect(() => crates(metadata, ["host"])).toThrow("linked 1.0.0 names no license");
});

test("only license files are taken for licenses", () => {
  const files = { LICENSE: "a", "NOTICE.md": "b", "license.rs": "c", "README.md": "d" };
  crate("files", { ...files, "bundle.js.LICENSE.txt": "e" });
  expect(licenseTexts(join(root, "files")).sort()).toEqual(["a", "b", "e"]);
});

test("a bundled package without any license is refused", () => {
  const named = { name: "a", version: "1.0.0", identifier: "MIT", text: "Text." };
  expect(bundled([named])).toMatchObject([{ name: "a 1.0.0", license: "MIT", texts: ["Text."] }]);
  expect(() => bundled([{ name: "b", version: "2.0.0" }])).toThrow("b 2.0.0 names no license");
});

test("styles and fonts of a package are named with every license that it ships", () => {
  const about = JSON.stringify({ version: "3.0.0", license: "Apache-2.0" });
  const files = { LICENSE: "Apache.", "THIRD-PARTY-LICENSES.txt": "Fonts.", NOTICE: "Notice." };
  crate("modules/look", { ...files, "package.json": about });
  crate("modules/bare", { "package.json": about });
  const [look] = styles(join(root, "modules"), ["look"]);
  expect(look).toMatchObject({ name: "look 3.0.0", license: "Apache-2.0" });
  expect(look?.texts.toSorted()).toEqual(["Apache.", "Fonts.", "Notice."]);
  expect(() => styles(join(root, "modules"), ["bare"])).toThrow("bare has no license text");
});

test("a text that several components share is printed once, and none is left out", () => {
  const component = (name: string, texts: string[]) => ({
    name,
    license: "MIT",
    origin: `${name}'s author`,
    texts,
  });
  const said = notices([
    component("b 1", ["Shared.\n", "Shared."]),
    component("a 1", ["Shared."]),
    component("c 1", []),
    component("a 1", ["Shared."]),
  ]);
  expect(said.split("Shared.")).toHaveLength(2);
  expect(said.match(/^a 1: MIT$/gmu)).toHaveLength(1);
  expect(said).toMatch(/=\na 1\nb 1\n=/u);
  expect(said).toContain("c 1: MIT (c 1's author)");
});
