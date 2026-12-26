import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { generateReference, OUTPUT_PATH } from "./generate-reference";

test("the reference tables match the commands, the codes and the schemas that they describe", () => {
  const generated = generateReference();
  expect(readFileSync(OUTPUT_PATH, "utf8")).toBe(generated);
  const { cliCommands } = JSON.parse(generated) as { cliCommands: { name: string }[] };
  expect(cliCommands.map(({ name }) => name)).toEqual([
    "deploy",
    "destroy",
    "example",
    "init",
    "test",
    "validate",
    "verify-tutorial",
  ]);
});
