import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { relative } from "node:path";
import { extracted } from "./extract";

test("the committed styles, class names and icons are those of Cloudscape", async () => {
  const written = await extracted();
  expect(written.size).toBe(3);
  for (const [file, content] of written) {
    // Whoever uses another class or icon runs `bun run cloudscape`.
    const same = readFileSync(file, "utf8") === content;
    expect([relative(process.cwd(), file), same]).toEqual([relative(process.cwd(), file), true]);
  }
});
