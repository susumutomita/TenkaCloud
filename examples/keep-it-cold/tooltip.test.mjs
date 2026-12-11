import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { placeTip, TIP_GAP_PX, VIEWPORT_MARGIN_PX } from "./web/tooltip-position.js";

const viewport = { width: 400, height: 300 };
const tip = { width: 120, height: 40 };
const anchorAt = (left, top, width = 80, height = 30) => ({ left, top, width, height, right: left + width, bottom: top + height });

test("a tip sits centred below its control when there is room", () => {
  const anchor = anchorAt(140, 50);
  assert.deepEqual(placeTip(anchor, tip, viewport), { left: 120, top: 80 + TIP_GAP_PX, placement: "below" });
});

test("a tip flips above a control near the bottom edge", () => {
  const anchor = anchorAt(140, 240);
  assert.deepEqual(placeTip(anchor, tip, viewport), { left: 120, top: 240 - TIP_GAP_PX - tip.height, placement: "above" });
});

test("a tip never leaves the viewport sideways or upward", () => {
  assert.equal(placeTip(anchorAt(0, 50, 20), tip, viewport).left, VIEWPORT_MARGIN_PX);
  assert.equal(placeTip(anchorAt(390, 50, 10), tip, viewport).left, viewport.width - tip.width - VIEWPORT_MARGIN_PX);
  const tall = { width: 120, height: 290 };
  assert.equal(placeTip(anchorAt(140, 5), tall, viewport).top, VIEWPORT_MARGIN_PX);
});

test("a tip wider than the viewport pins to the left margin", () => {
  assert.equal(placeTip(anchorAt(140, 50), { width: 500, height: 40 }, viewport).left, VIEWPORT_MARGIN_PX);
});

test("every static control explains itself on hover and the app mounts the tips", () => {
  const markup = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./web/app.js", import.meta.url), "utf8");
  const buttons = markup.match(/<button\b[^>]*>/g) ?? [];
  const unexplained = buttons.filter((tag) => !/type="submit"/.test(tag) && !/data-tip="[^"]+"/.test(tag));
  assert.deepEqual(unexplained, []);
  assert.match(app, /import \{ mountTooltips \} from "\.\/tooltip\.js"/);
  assert.match(app, /mountTooltips\(\);/);
});
