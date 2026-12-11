import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { JSDOM } from "jsdom";

const source = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const styles = [
  "../../packages/web-kit/src/brand/brand.css",
  "./web/style.css",
  "./web/theme.css",
];

function luminance(color) {
  const rgb = color.match(/\d+(?:\.\d+)?/g).slice(0, 3);
  return rgb.map((channel) => {
    const value = Number(channel) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  }).reduce((total, value, index) => total + value * [0.2126, 0.7152, 0.0722][index], 0);
}

function assertReadable(window, element) {
  const style = (node) => window.getComputedStyle(node);
  let background = element;
  while (style(background).backgroundColor === "rgba(0, 0, 0, 0)") {
    background = background.parentElement;
    assert.ok(background, "The panel should paint an opaque background");
  }
  const a = luminance(style(element).color);
  const b = luminance(style(background).backgroundColor);
  const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  assert.ok(ratio >= 4.5, `${element.textContent.trim()}: ${ratio.toFixed(2)}:1`);
}

test("beginner log history keeps normal text readable in the light theme", () => {
  const css = styles.map((path) => `<style>${source(path)}</style>`).join("");
  const { window } = new JSDOM(source("./web/index.html").replace("</head>", css + "</head>"));
  try {
    const { document } = window;
    document.body.dataset.playMode = "beginner";
    document.querySelector("#termPanel").hidden = false;
    document.querySelector("#incidentRecord").hidden = false;
    const time = document.querySelector("#incidentTime");
    time.textContent = "00:00";
    const history = document.querySelector("#logFeedback");
    history.hidden = false;
    history.innerHTML = "<strong>00:00 ｜ AWSの履歴</strong><p>この時刻に該当する変更はありません。</p>";
    const buttons = Array.from(document.querySelectorAll(".log-shortcuts button")).slice(1);
    for (const active of buttons) {
      for (const button of buttons) {
        button.setAttribute("aria-pressed", String(button === active));
        assertReadable(window, button);
      }
      for (const tone of ["", "good"]) {
        history.dataset.tone = tone;
        for (const line of history.children) assertReadable(window, line);
      }
    }
    for (const element of [time, document.querySelector("#incidentRecord b")]) {
      assertReadable(window, element);
    }
  } finally {
    window.close();
  }
});

test("fridge guidance remains readable and the first control stands out from the scene", () => {
  const css = styles.map((path) => `<style>${source(path)}</style>`).join("");
  const { window } = new JSDOM(source("./web/index.html").replace("</head>", css + "</head>"));
  try {
    const { document } = window;
    document.body.dataset.playMode = "beginner";
    document.querySelector("#arena").setAttribute("data-first-cooling", "");
    const cooling = document.querySelector("#sendCold");
    cooling.hidden = false;
    const getStyle = (element) => window.getComputedStyle(element);
    assertReadable(window, cooling);
    const button = luminance(getStyle(cooling).backgroundColor);
    const panel = luminance(getStyle(document.querySelector("#kitchenHud")).backgroundColor);
    assert.ok((Math.max(button, panel) + 0.05) / (Math.min(button, panel) + 0.05) >= 3,
      "First action should be visibly distinct from the fridge scene.");

    for (const id of ["fridgeFeedback", "cloudFeedback"]) {
      const guidance = document.getElementById(id);
      guidance.hidden = false;
      guidance.textContent = "次に取る操作の案内";
      for (const tone of ["", "good", "bad"]) {
        guidance.dataset.tone = tone;
        assertReadable(window, guidance);
      }
    }
  } finally {
    window.close();
  }
});
