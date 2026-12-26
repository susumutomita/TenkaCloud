/**
 * Takes what the screens in Rust use of Cloudscape, the design system of the AWS console: its
 * styles, its class names and its icons, as its own package has them.
 *
 * The screens name a class as `cs::button::VARIANT_PRIMARY` and an icon as `svg::REFRESH`. This
 * writes those constants, and the rules of exactly those classes. A name that Cloudscape does not
 * have is an error here, and one that was not written yet does not compile.
 *
 *     bun run cloudscape
 */
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve } from "node:path";
import postcss, { type AtRule, type Container, type Rule } from "postcss";
import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

const root = resolve(import.meta.dir, "../..");
const crates = join(root, "rust/crates");
const packaged = createRequire(import.meta.url);
const components = dirname(packaged.resolve("@cloudscape-design/components/package.json"));
const globals = dirname(packaged.resolve("@cloudscape-design/global-styles/package.json"));

/** `internal/components/menu-dropdown` is `menu_dropdown`, `table/body-cell` is
 * `table::body_cell`, and `variant-h1` is `VARIANT_H1`. Rust keeps the word `box` for itself. */
const moduleName = (path: string) =>
  path
    .replace(/^internal\/components\//, "")
    .replace(/^box$/, "text")
    .replaceAll("-", "_")
    .replaceAll("/", "::");
const constantName = (name: string) => name.replaceAll("-", "_").toUpperCase();

function rustSources(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true, recursive: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".rs"))
    .map((entry) => join(entry.parentPath, entry.name))
    .filter((file) => !file.endsWith("ui/src/cloudscape.rs"))
    .sort((a, b) => a.localeCompare(b))
    .map((file) => readFileSync(file, "utf8"));
}

/** The class names of each part of the package, by the names that Rust has for them. */
function classNames(): Map<string, Map<string, string>> {
  const found = new Map<string, Map<string, string>>();
  for (const entry of readdirSync(components, { withFileTypes: true, recursive: true })) {
    const path = relative(components, entry.parentPath ?? "");
    if (entry.name !== "styles.css.js" || path.includes("test-classes")) continue;
    const source = readFileSync(join(components, path, entry.name), "utf8");
    const literal = /export default (\{[\s\S]*\});/.exec(source)?.[1];
    if (literal === undefined) throw new Error(`${path} has class names of an unknown form.`);
    const names = Object.entries(JSON.parse(literal) as Record<string, string>);
    found.set(moduleName(path), new Map(names.map(([name, of]) => [constantName(name), of])));
  }
  return found;
}

const isFile = (path: string) => statSync(path, { throwIfNoEntry: false })?.isFile() === true;

/** The style sheets in the order in which a page with the package's own components loads them. */
function styleSheets(): string[] {
  const seen = new Set<string>();
  const sheets: string[] = [];
  const visit = (file: string) => {
    if (seen.has(file)) return;
    seen.add(file);
    const source = readFileSync(file, "utf8");
    for (const [, to] of source.matchAll(/(?:from|import)\s*['"](\.[^'"]+)['"]/g)) {
      const next = join(dirname(file), to as string);
      if (next.endsWith(".css")) sheets.push(next);
      else visit([next, `${next}.js`, join(next, "index.js")].find(isFile) as string);
    }
  };
  visit(join(components, "index.js"));
  return [...new Set(sheets)];
}

/** The text of a selector outside of its functions of one of these names, and inside of them. */
function apart(selector: string, functions: RegExp): { outside: string; inside: string[] } {
  let outside = "";
  const inside: string[] = [];
  let at = 0;
  while (at < selector.length) {
    const call = functions.exec(selector.slice(at));
    if (call === null) break;
    const from = at + call.index + call[0].length;
    let depth = 1;
    let to = from;
    while (depth > 0) {
      depth += { "(": 1, ")": -1 }[selector[to] ?? ")"] ?? 0;
      to += 1;
    }
    outside += selector.slice(at, at + call.index);
    inside.push(selector.slice(from, to - 1));
    at = to;
  }
  return { outside: outside + selector.slice(at), inside };
}

const classesOf = (selector: string) =>
  [...selector.matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)].map((found) => found[1] as string);

/** Whether an element with nothing but the used classes can be meant. */
function isMeant(selector: string, used: ReadonlySet<string>): boolean {
  const { outside: positive } = apart(selector, /:not\(/);
  const { outside, inside } = apart(positive, /:(?:is|where|has|host)\(/);
  const needed = classesOf(outside);
  const some = inside.map(classesOf).filter((names) => names.length > 0);
  return (
    (needed.length + some.length > 0 || selector === "body") &&
    needed.every((name) => used.has(name)) &&
    some.every((names) => names.some((name) => used.has(name)))
  );
}

function reduceRule(rule: Rule, used: ReadonlySet<string>): void {
  const meant = rule.selectors.filter((selector) => isMeant(selector, used));
  if (meant.length > 0) rule.selectors = meant;
  rule.walkComments((comment) => void comment.remove());
  if (meant.length === 0 || rule.nodes.length === 0) rule.remove();
}

function reduce(container: Container, used: ReadonlySet<string>): void {
  container.each((node) => {
    if (node.type === "comment") node.remove();
    if (node.type === "rule") reduceRule(node as Rule, used);
    if (node.type !== "atrule" || (node as AtRule).name === "keyframes") return;
    const rule = node as AtRule;
    if (rule.nodes !== undefined) reduce(rule, used);
    if (rule.nodes === undefined || rule.nodes.length === 0) rule.remove();
  });
}

const variables = (text: string) =>
  [...text.matchAll(/var\((--[\w-]+)/g)].map((found) => found[1] as string);

function styles(used: ReadonlySet<string>): string {
  const all = postcss.root();
  for (const sheet of styleSheets()) {
    const parsed = postcss.parse(readFileSync(sheet, "utf8"), { from: sheet });
    reduce(parsed, used);
    all.append(parsed.nodes);
  }
  // The theme says what a variable is in a place of its own, such as the bar at the top. There
  // only what the rules ask for counts. On the whole page a rule brings the value along, so only
  // what those places refer to has to be known.
  const theme = ({ parent }: { parent?: unknown }) =>
    (parent as AtRule | undefined)?.params === "awsui-base-theme";
  const asked = new Set<string>();
  const referred = new Set<string>();
  all.walkDecls(({ parent, value }) => {
    if (!theme(parent as Rule)) for (const name of variables(value)) asked.add(name);
  });
  const keep = (whole: boolean, names: ReadonlySet<string>) =>
    all.walkRules((rule) => {
      if (!theme(rule) || (rule.selector === "body") !== whole) return;
      rule.each((node) => {
        if (node.type !== "decl") return;
        if (!names.has(node.prop)) node.remove();
        else for (const name of variables(node.value)) referred.add(name);
      });
      if (rule.nodes.length === 0) rule.remove();
    });
  keep(false, asked);
  keep(true, referred);
  const registered = new Set<string>();
  all.walkAtRules("property", (rule) => {
    if (registered.has(rule.params)) rule.remove();
    registered.add(rule.params);
  });
  const played = new Set<string>();
  all.walkDecls(/^animation/, (declaration) => {
    for (const word of declaration.value.split(/[\s,]+/)) played.add(word);
  });
  all.walkAtRules("keyframes", (rule) => {
    if (!played.has(rule.params)) rule.remove();
  });
  return all.toString();
}

interface Module {
  readonly names: Map<string, string>;
  readonly inside: Map<string, Module>;
}

const sorted = <V>(map: ReadonlyMap<string, V>) => [...map].sort(([a], [b]) => a.localeCompare(b));

/** The constants of a module, and the modules inside of it. */
function modules({ names, inside }: Module, indent: string): string {
  const constants = sorted(names).map(
    ([name, value]) => `${indent}pub const ${name}: &str = "${value}";\n`,
  );
  const deeper = `${indent}    `;
  const below = sorted(inside).map(
    ([name, module]) => `\n${indent}pub mod ${name} {\n${modules(module, deeper)}${indent}}\n`,
  );
  return constants.join("") + below.join("");
}

const written = "Written by scripts/cloudscape/extract.ts. Do not edit.";

/** What the screens name of Cloudscape: classes by their modules, icons, and classes in full. */
function wanted(sources: readonly string[]) {
  const classes = new Map<string, Set<string>>();
  const icons = new Set<string>();
  const full = new Set<string>();
  for (const source of sources) {
    for (const [, module, name] of source.matchAll(/\bcs::([a-z][\w:]*)::([A-Z]\w*)/g)) {
      const names = classes.get(module as string) ?? new Set();
      classes.set(module as string, names.add(name as string));
    }
    for (const [, name] of source.matchAll(/\bsvg::([A-Z]\w*)/g)) icons.add(name as string);
    for (const [name] of source.matchAll(/\bawsui-[a-z][a-z-]*/g)) full.add(name);
  }
  return { classes, icons, full };
}

/** The place of a module like `table::body_cell` below `top`. */
function place(top: Module, path: string): Module {
  let here = top;
  for (const step of path.split("::")) {
    const next = here.inside.get(step) ?? { names: new Map(), inside: new Map() };
    here.inside.set(step, next);
    here = next;
  }
  return here;
}

/** The constants of the drawings of these icons. */
async function drawings(icons: ReadonlySet<string>): Promise<string> {
  const drawn = (await import(join(components, "icon/generated/icons.js"))) as {
    default: Record<string, ReactElement>;
  };
  const all = new Map(
    Object.entries(drawn.default).map(([name, icon]) => [constantName(name), icon]),
  );
  const constants = [...icons]
    .sort((a, b) => a.localeCompare(b))
    .map((name) => {
      const icon = all.get(name);
      if (icon === undefined) throw new Error(`Cloudscape has no icon ${name}.`);
      return `    pub const ${name}: &str = r#"${renderToStaticMarkup(icon)}"#;\n`;
    });
  return `\n/// The drawings of icons.\npub mod svg {\n${constants.join("")}}\n`;
}

/** What belongs into the files, by their paths. */
export async function extracted(): Promise<ReadonlyMap<string, string>> {
  const known = classNames();
  const { classes, icons, full } = wanted(rustSources(crates));
  const top: Module = { names: new Map(), inside: new Map() };
  const taken = [...classes].flatMap(([module, names]) =>
    [...names].map((name) => {
      const value = known.get(module)?.get(name);
      if (value === undefined) throw new Error(`Cloudscape has no cs::${module}::${name}.`);
      place(top, module).names.set(name, value);
      return { name: `cs::${module}::${name}`, classes: value.split(" ") };
    }),
  );
  const svg = await drawings(icons);
  const drawn = [...svg.matchAll(/class="([^"]+)"/g)].map((found) => found[1] as string);
  const rules = styles(
    new Set([
      ...full,
      ...taken.flatMap((each) => each.classes),
      ...drawn.flatMap((names) => names.split(" ")),
    ]),
  );
  const without = taken.filter((each) => !each.classes.some((one) => rules.includes(`.${one}`)));
  if (without.length > 0)
    throw new Error(`No rule is about ${without.map(({ name }) => name).join(", ")}.`);
  const { version } = packaged("@cloudscape-design/components/package.json") as { version: string };
  const rust = `//! Class names and icons of Cloudscape. ${written}\n${modules(top, "")}${svg}`;
  const css = `/*
 Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
 SPDX-License-Identifier: Apache-2.0

 The rules of Cloudscape ${version} for the classes that the screens use. ${written}
*/
${rules}
`;
  // What it says about plain elements gives way to what the pages say about them.
  const global = `@layer global {\n${readFileSync(join(globals, "index.css"), "utf8")}\n}\n`;
  return new Map([
    [join(crates, "ui/src/cloudscape.rs"), rust],
    [join(crates, "ui/web/cloudscape.css"), css],
    [join(crates, "ui/web/cloudscape-global.css"), global],
  ]);
}

if (import.meta.main) {
  for (const [file, content] of await extracted()) writeFileSync(file, content);
}
