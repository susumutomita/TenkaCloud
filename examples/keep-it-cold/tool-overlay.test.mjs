import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { JSDOM } from "jsdom";
import { mountToolOverlay } from "./web/tool-overlay.js";

test("both tools expand and return without replacing their stateful DOM nodes", () => {
  const html = readFileSync(new URL("./web/index.html", import.meta.url), "utf8");
  const { window } = new JSDOM(html);
  const { document } = window;
  const q = (id) => document.getElementById(id);
  const dialog = q("toolOverlay");
  dialog.showModal = () => dialog.setAttribute("open", "");
  dialog.close = () => dialog.removeAttribute("open");
  const viewport = new window.EventTarget();
  Object.assign(viewport, { width: 390, height: 520, offsetLeft: 0, offsetTop: 0 });
  const overlay = mountToolOverlay(dialog, { visualViewport: viewport });
  for (const [panelId, triggerId, name] of [
    ["termPanel", "expandTerminal", "terminal"],
    ["cloudPanel", "expandConsole", "console"],
  ]) {
    const panel = q(panelId);
    const trigger = q(triggerId);
    const previousParent = panel.parentElement;
    overlay.bind(trigger, panel, name, name);
    panel.hidden = false;
    trigger.click();
    assert.equal(dialog.dataset.tool, name);
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.equal(dialog.querySelector("#" + panelId), panel);
    assert.equal(dialog.style.getPropertyValue("--tool-height"), "520px");
    viewport.height = 275;
    viewport.dispatchEvent(new window.Event("resize"));
    assert.equal(dialog.style.getPropertyValue("--tool-height"), "275px");
    viewport.height = 520;
    dialog.querySelector("[data-tool-exit]").click();
    assert.equal(panel.parentElement, previousParent);
    assert.equal(document.querySelector("#" + panelId), panel);
    assert.equal(trigger.getAttribute("aria-expanded"), "false");
    assert.equal(dialog.open, false);
  }
  window.close();
});
