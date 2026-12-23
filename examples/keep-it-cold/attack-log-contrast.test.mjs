import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { JSDOM } from "jsdom";

function luminance(rgb) {
  return rgb.match(/\d+/g).slice(0, 3).map((channel) => {
    const n = Number(channel) / 255;
    return n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
  }).reduce((total, value, index) => total + value * [0.2126, 0.7152, 0.0722][index], 0);
}

test("a player can read the timestamp on the highlighted incident row", () => {
  const styles = ["style", "theme"].map((name) =>
    readFileSync(new URL(`./web/${name}.css`, import.meta.url), "utf8")).join("\n");
  const { window } = new JSDOM(`<!doctype html><style>${styles}</style>
    <ul class="log-entries">
      <li><time>00:00</time><p class="attack-note">ハッキング</p></li>
      <li><time>00:01</time><p>通常の操作</p></li>
    </ul>`);
  try {
    const [incident, normal] = window.document.querySelectorAll("time");
    const paint = (element) => window.getComputedStyle(element);
    const fg = luminance(paint(incident).color);
    const bg = luminance(paint(incident.closest("li")).backgroundColor);
    const ratio = (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05);
    assert.ok(ratio >= 4.5, `The highlighted timestamp contrast was ${ratio.toFixed(2)}:1`);
    assert.notEqual(paint(incident).color, paint(normal).color);
  } finally {
    window.close();
  }
});

test("the evidence panel text contrasts with its background", () => {
  const styles = ["../../packages/web-kit/src/brand/brand.css", "./web/style.css", "./web/theme.css"]
    .map((path) => readFileSync(new URL(path, import.meta.url), "utf8")).join("\n");
  const html = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const { window } = new JSDOM(html.replace("</head>", `<style>${styles}</style></head>`));
  try {
    const evidence = window.document.querySelector("#awsEvidence");
    const paint = window.getComputedStyle(evidence);
    const fg = luminance(paint.color);
    const bg = luminance(paint.backgroundColor);
    const ratio = (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05);
    assert.ok(ratio >= 4.5, `The evidence panel contrast was ${ratio.toFixed(2)}:1`);
  } finally {
    window.close();
  }
});

function assertReadable(window, element, minimum = 4.5, against = undefined) {
  const paint = (node) => window.getComputedStyle(node);
  let surface = against ?? element;
  while (["", "rgba(0, 0, 0, 0)"].includes(paint(surface).backgroundColor)) {
    surface = surface.parentElement;
    assert.ok(surface, "The panel should paint an opaque background");
  }
  const text = luminance(against ? paint(element).backgroundColor : paint(element).color);
  const back = luminance(paint(surface).backgroundColor);
  const ratio = (Math.max(text, back) + 0.05) / (Math.min(text, back) + 0.05);
  assert.ok(ratio >= minimum, `${element.id || element.textContent.trim()}: ${ratio.toFixed(2)}:1`);
}

function beginnerPage() {
  const styles = ["../../packages/web-kit/src/brand/brand.css", "./web/style.css", "./web/theme.css"]
    .map((path) => `<style>${readFileSync(new URL(path, import.meta.url), "utf8")}</style>`).join("");
  const html = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const { window } = new JSDOM(html.replace("</head>", `${styles}</head>`));
  window.document.body.dataset.playMode = "beginner";
  return window;
}

test("an empty log result and the log buttons stay readable in the light theme", () => {
  const window = beginnerPage();
  try {
    const { document } = window;
    document.querySelector("#termPanel").hidden = false;
    const finding = document.querySelector("#logFeedback");
    finding.hidden = false;
    finding.innerHTML = "<strong>00:00 ｜ AWSの履歴</strong><p>この時刻に該当する変更はありません。</p>";
    const buttons = Array.from(document.querySelectorAll(".log-shortcuts button")).slice(1);
    assert.ok(buttons.length >= 2);
    for (const active of buttons) {
      for (const button of buttons) {
        button.setAttribute("aria-pressed", String(button === active));
        assertReadable(window, button);
      }
    }
    for (const line of finding.children) assertReadable(window, line);
    const cloud = document.querySelector("#cloudFeedback");
    cloud.hidden = false;
    cloud.textContent = "次に取る操作の案内";
    assertReadable(window, cloud);
  } finally {
    window.close();
  }
});

test("the first cooling button stands out from the burning panel", () => {
  const window = beginnerPage();
  try {
    const { document } = window;
    document.querySelector("#arena").setAttribute("data-first-cooling", "");
    const readout = document.querySelector("#fridgeReadout");
    readout.setAttribute("data-burning", "");
    const cool = document.querySelector("#sendCold");
    cool.hidden = false;
    assertReadable(window, cool);
    assertReadable(window, cool, 3, readout);
  } finally {
    window.close();
  }
});
