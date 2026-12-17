import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { JSDOM } from "jsdom";
import { mountPracticeTools } from "./practice/shared-mounts.mjs";
import { applyGameLanguage, gameLanguage, say } from "./web/language.js";
import { practiceGuide } from "./web/practice-guide.js";

const html = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
const entry = "https://tenkacloud.com/keep-it-cold/?mode=practice";

test("English reaches the game shell, practice guide and simulator tools", () => {
  const { window } = new JSDOM(html);
  const { document } = window;
  assert.equal(applyGameLanguage(document, entry + "&lang=en"), "en");
  assert.equal(document.documentElement.lang, "en");
  const langLink = document.querySelector('#openingLanguages a[hreflang="ja"]');
  assert.equal(new URL(langLink.href).searchParams.get("mode"), "practice");
  assert.equal(new URL(langLink.href).searchParams.get("lang"), "ja");
  assert.equal(document.querySelector("#openingTitle").textContent, "Stop the fridge hack!");
  assert.equal(document.querySelector("#openingDescription strong").textContent, "70°C");
  assert.equal(document.querySelector("#practiceOpenTerminal").textContent, "Open the terminal");
  assert.ok(document.querySelector("#fridgeTab svg"));
  assert.equal(document.querySelector("#roundWasteLabel").getAttribute("aria-label"), "Food discarded");
  assert.equal(document.querySelector("#roundCancelledLabel").getAttribute("aria-label"), "Orders cancelled");
  const resultExit = document.querySelector("#roundResult #viewGameBoard");
  assert.equal(resultExit.textContent, "View the game board");
  assert.equal(resultExit.type, "submit");
  assert.equal(resultExit.form.getAttribute("method"), "dialog");
  assert.match(practiceGuide({ phase: "running", target: 70 }, "en").text, /Open the Terminal/);
  const { consoleRoot } = mountPracticeTools(document, (ja, en) => say(ja, en, "en"));
  assert.equal(consoleRoot.getAttribute("aria-label"), "AWS-compatible practice console");
  window.close();
});

test("Japanese remains the default and keeps the original shell", () => {
  const { window } = new JSDOM(html);
  const { document } = window;
  assert.equal(gameLanguage(entry), "ja");
  assert.equal(gameLanguage(entry + "&lang=unknown"), "ja");
  assert.equal(applyGameLanguage(document, entry + "&lang=ja"), "ja");
  assert.equal(document.querySelector("#openingTitle").textContent, "冷蔵庫をハッキングから守れ！");
  assert.equal(document.querySelector("#roundResult #viewGameBoard").textContent, "盤面を見る");
  assert.match(practiceGuide({ phase: "running", target: 70 }).text, /^「ターミナル」/);
  window.close();
});

test("every static tooltip and the exercise code comment use the selected language", async () => {
  const { window } = new JSDOM(html);
  const { document } = window;
  const { starterSource, sourceMode } = await import("./web/player.js");
  const english = "https://tenkacloud.com/keep-it-cold/?lang=en";
  applyGameLanguage(document, english);
  const jp = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u;
  for (const el of document.querySelectorAll("[data-tip]"))
    assert.doesNotMatch(el.dataset.tip, jp, el.id || el.textContent);
  assert.equal(document.querySelector("#labSignIn .tag").textContent, "Simulation");
  assert.doesNotMatch(starterSource("en"), jp);
  assert.equal(sourceMode(starterSource("en")), sourceMode(starterSource("ja")));
  assert.match(starterSource("ja"), jp);
  window.close();
});
