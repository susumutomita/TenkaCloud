import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runsPractice } from "./web/browser-support.js";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");

test("only the 64-bit edition needs a browser with JSPI", () => {
  const jspi = { Suspending: Object, promising: Object };
  assert.equal(runsPractice("arm64-practice.mjs", jspi), true);
  for (const wasm of [null, {}, { Suspending: jspi.Suspending }, { promising: jspi.promising }]) {
    assert.equal(runsPractice("arm64-practice.mjs", wasm), false);
    assert.equal(runsPractice("shared-practice.mjs", wasm), true);
    assert.equal(runsPractice(undefined, wasm), true);
  }
});

test("an unsupported browser is told before anything is downloaded, and can play the beginner edition", () => {
  const app = read("./web/app.js");
  const launch = app.slice(app.indexOf("async function launchPractice("));
  assert.ok(launch.indexOf("!practiceRuns") > 0);
  assert.ok(launch.indexOf("!practiceRuns") < launch.indexOf("await import("));
  const offer = app.slice(app.indexOf("function offerPracticeStart("), app.indexOf("// Every attempt starts"));
  assert.match(offer, /q\("startStory"\)\.hidden = !practiceRuns;/);
  assert.match(offer, /q\("startWithoutHints"\)\.hidden = !practiceRuns;/);
  assert.match(offer, /q\("playBeginner"\)\.hidden = practiceRuns;/);
  assert.match(offer, /q\("playBeginner"\)\.href = `\.\/\?lang=\$\{language\}`;/);
  assert.match(read("./web/index.html"), /<a id="playBeginner" class="outcome-share" hidden>/);
});
