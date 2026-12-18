import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";

test("the legacy fridge CLI only dispatches documented actions with the correct arguments", () => {
  const source = readFileSync(new URL("./shared-practice.mjs", import.meta.url), "utf8");
  const template = source.match(/^ {2}fridge:\x60(#!\/bin\/sh[\s\S]*?)^\x60,/m)?.[1];
  assert.ok(template);
  // Replace only dispatch with an observable no-op; the test never starts the guest.
  const script = template
    // Decode each template escape once; never reprocess the decoded text.
    .replace(/\\([\\$])/g, "$1")
    .replaceAll("exec /tmp/guest-seed", "printf '%s\\n'");
  const run = (args) => spawnSync("/bin/sh", ["-c", script, "fridge", ...args], { encoding: "utf8" });
  for (const args of [
    [],
    ["70"],
    ["cool"],
    ["cool", "70"],
    ["cool", "04"],
    ["cool", "4", "extra"],
    ["protect-storage", "extra"],
    ["reopen", "extra"],
  ]) {
    const result = run(args);
    assert.equal(result.status, 2, JSON.stringify(args));
    assert.equal(result.stdout, "", JSON.stringify(args));
    assert.match(result.stderr, /^Usage: fridge cool 4\b/);
  }
  for (const args of [["cool", "4"], ["protect-storage"], ["reopen"]]) {
    const result = run(args);
    assert.equal(result.status, 0, JSON.stringify(args));
    assert.equal(result.stdout, args[0] + "\n");
    assert.equal(result.stderr, "");
  }
});
