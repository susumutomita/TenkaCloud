import { describe, expect, it } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Glob } from "bun";

/**
 * Issue #3452: the `tenkacloud-setup` skill hands users make targets and `make local` flags to
 * run, and matches host messages to their causes. These checks read the skill, the Makefile and
 * the sources as they are, so renaming or removing a target or message fails here instead of in a
 * user's terminal. `rust/crates/cli/src/options.rs` tests that the host accepts its flags. The
 * diagnosis table puts repository messages in code spans and quotes other tools' messages as
 * plain text.
 */

const ROOT = join(import.meta.dir, "..", "..");
const SKILL_PATH = ".claude/skills/tenkacloud-setup/SKILL.md";
const skill = readFileSync(join(ROOT, SKILL_PATH), "utf8");

const FENCE = /^[ \t]*```[^\n]*\n([\s\S]*?)^[ \t]*```/gmu;

/** Fenced blocks and inline code spans: the skill writes every command in one of them. */
function codeIn(markdown: string): string[] {
  const fenced = [...markdown.matchAll(FENCE)].map((match) => match[1]);
  const inline = [...markdown.replace(FENCE, "").matchAll(/`([^`\n]+)`/gu)].map(
    (match) => match[1],
  );
  return [...fenced, ...inline];
}

function unique(values: readonly string[]): string[] {
  return [...new Set(values)];
}

const code = codeIn(skill);

function makefileTargets(): Set<string> {
  const makefile = readFileSync(join(ROOT, "Makefile"), "utf8");
  return new Set([...makefile.matchAll(/^([\w-]+)\s*:(?!=)/gmu)].map((match) => match[1]));
}

describe("tenkacloud-setup skill", () => {
  it("names only make targets that the Makefile defines", () => {
    const targets = makefileTargets();
    const named = unique(
      code.flatMap((text) => [...text.matchAll(/\bmake ([a-z][\w-]*)/gu)].map((match) => match[1])),
    );
    expect(named.filter((target) => !targets.has(target))).toEqual([]);
  });

  it("quotes in the diagnosis table only messages that the host or scripts/ prints", () => {
    const quoted = unique(
      skill
        .split("\n")
        .filter((line) => line.startsWith("| "))
        .flatMap((line) =>
          [...line.split("|")[1].matchAll(/`([^`]+)`/gu)].map((match) => match[1]),
        ),
    );
    const sources = ["scripts/**/*.ts", "rust/crates/**/*.rs"]
      .flatMap((pattern) => [...new Glob(pattern).scanSync(ROOT)])
      .filter((file) => !file.endsWith(".test.ts"))
      // Rust continues a string on the next line after a backslash.
      .map((file) => readFileSync(join(ROOT, file), "utf8").replace(/\\\n\s*/gu, ""));
    expect(quoted.filter((message) => !sources.some((source) => source.includes(message)))).toEqual(
      [],
    );
  });
});
