import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { JSDOM } from "jsdom";
import { COPY } from "../../landing/stop-the-leak/copy.js";

/**
 * Link previews read the served HTML, not the text that app.js puts on screen. So a link shared
 * in another language needs a page whose static title, description and image are in it.
 */
const directory = join(import.meta.dir, "../../landing/stop-the-leak");
export const EXERCISE_LOCALES = ["en", "es"];

export const exercisePagePath = (locale) => join(directory, locale, "index.html");

export function generateExercisePage(locale) {
  const dom = new JSDOM(readFileSync(join(directory, "index.html"), "utf8"));
  const { document } = dom.window;
  const copy = COPY[locale];
  const set = (selector, attribute, value) => {
    const node = document.querySelector(selector);
    if (!node) throw new Error(`landing/stop-the-leak/index.html has no ${selector}`);
    node.setAttribute(attribute, value);
  };
  const url = `https://tenkacloud.com/stop-the-leak/${locale}/`;

  document.documentElement.lang = locale;
  document.documentElement.dataset.staticLang = locale;
  document.title = copy.pageTitle;
  set('meta[name="description"]', "content", copy.description);
  set('link[rel="canonical"]', "href", url);
  set('meta[property="og:title"]', "content", copy.pageTitle);
  set('meta[property="og:description"]', "content", copy.description);
  set('meta[property="og:url"]', "content", url);
  set(
    'meta[property="og:image"]',
    "content",
    `https://tenkacloud.com/assets/stop-the-leak/og.${locale}.png`,
  );
  set('meta[property="og:image:alt"]', "content", copy.imageAlt);
  set("#ja", "aria-pressed", "false");
  set(`#${locale}`, "aria-pressed", "true");
  set("#home", "href", "/index.en.html");
  set("#games", "href", "/portal-demo/?demo=1&goto=%2Fproblems%3Flang%3Den");
  set("#next-host", "href", "/docs/getting-started/index.en.html#local-start");
  set("#next-compare", "href", "/index.en.html#environments");
  for (const node of document.querySelectorAll("[data-t]"))
    node.textContent = copy[node.dataset.t];
  // This page is one directory deeper than its source.
  for (const [selector, attribute] of [
    ["link[rel=stylesheet]", "href"],
    ["script[src]", "src"],
    ["link[rel=icon]", "href"],
  ]) {
    const value = document.querySelector(selector)?.getAttribute(attribute) ?? "";
    set(selector, attribute, value.startsWith("./") ? `.${value}` : `../${value}`);
  }
  const html = `${dom.serialize()}\n`;
  dom.window.close();
  return html;
}

export function writeExercisePages() {
  for (const locale of EXERCISE_LOCALES)
    writeFileSync(exercisePagePath(locale), generateExercisePage(locale));
}
