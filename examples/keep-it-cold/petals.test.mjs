import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PETAL_COLORS, PETAL_COUNT, petalPieces } from "./web/petal-pieces.js";

const seeded = (seed) => () => {
  seed = (seed * 16807) % 2147483647;
  return (seed - 1) / 2147483646;
};

test("petals stay inside the screen, fall for a bounded time and use the palette", () => {
  for (const seed of [1, 7, 42, 999, 123456]) {
    const pieces = petalPieces(seeded(seed));
    assert.equal(pieces.length, PETAL_COUNT);
    for (const p of pieces) {
      assert.ok(p.leftPercent >= 0 && p.leftPercent <= 100, `left ${p.leftPercent}`);
      assert.ok(p.fallS >= 3.2 && p.fallS <= 5.8, `fall ${p.fallS}`);
      assert.ok(p.delayS >= 0 && p.delayS <= 1.6);
      assert.ok(Math.abs(p.driftVw) <= 12);
      assert.ok(PETAL_COLORS.includes(p.color));
    }
  }
});

test("extreme random values still give valid petals", () => {
  for (const value of [0, 0.999999999]) {
    const [p] = petalPieces(() => value, 1);
    assert.ok(PETAL_COLORS.includes(p.color));
    assert.ok(p.leftPercent >= 0 && p.leftPercent <= 100);
  }
  assert.deepEqual(petalPieces(Math.random, 0), []);
});

test("petals fall only on a win and respect reduced motion", () => {
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const petals = readFileSync(new URL("./web/petals.js", import.meta.url), "utf8");
  assert.match(app, /if \(s\.phase === "win"\) showPetals\(result\)/);
  assert.match(petals, /prefers-reduced-motion: reduce\)"\)\.matches\) return/);
});
