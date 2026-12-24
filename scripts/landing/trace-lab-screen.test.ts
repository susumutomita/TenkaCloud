import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { JSDOM } from "jsdom";
import { mountLab } from "../../landing/trace-lab/app.js";
import { CONCEPTS } from "../../landing/trace-lab/concepts.js";
import { COPY } from "../../landing/trace-lab/copy.js";
import { EPISODES } from "../../landing/trace-lab/episodes/index.js";
import { SEASON } from "../../landing/trace-lab/season.js";
import { openStore } from "../../landing/trace-lab/store.js";
import { FIXTURE } from "./trace-lab-fixture";
import { type Checkpoint, type Episode, type Part, referenceValue } from "./trace-lab-format";

const html = readFileSync(join(import.meta.dir, "../../landing/trace-lab/index.html"), "utf8");
const [first]: Episode[] = EPISODES;
if (!first) throw new Error("Episode 1 is missing");
const episodes = [first, FIXTURE];

const GLOBALS = [
  "window",
  "document",
  "location",
  "history",
  "navigator",
  "Option",
  "getComputedStyle",
  "ResizeObserver",
] as const;
const originals = GLOBALS.map(
  (name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const,
);
let dom: JSDOM;

/** 同じ保存先のまま、ページを開き直す。 */
function open(storage: Storage, search = "?lang=ja") {
  dom = new JSDOM(html, { url: `https://lab.example/trace-lab/${search}` });
  const { window } = dom;
  // jsdom は配置を計算しないので、画面の幅・スクロール・大きさの監視だけを置き換える。
  Object.assign(window, {
    matchMedia: () => ({ matches: false, addEventListener: () => undefined }),
    scrollTo: () => undefined,
  });
  Object.assign(window.Element.prototype, { scrollIntoView: () => undefined });
  const values: Record<(typeof GLOBALS)[number], unknown> = {
    window,
    document: window.document,
    location: window.location,
    history: window.history,
    navigator: window.navigator,
    Option: window.Option,
    getComputedStyle: window.getComputedStyle.bind(window),
    ResizeObserver: class {
      observe() {
        return undefined;
      }
    },
  };
  for (const name of GLOBALS)
    Object.defineProperty(globalThis, name, { configurable: true, value: values[name] });
  mountLab({ episodes, concepts: CONCEPTS, season: SEASON, store: openStore(storage) });
}

function memoryStorage(): Storage {
  const values = new Map<string, string>();
  return {
    get length() {
      return values.size;
    },
    clear: () => {
      values.clear();
    },
    key: (index) => [...values.keys()][index] ?? null,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => {
      values.set(key, value);
    },
    removeItem: (key) => {
      values.delete(key);
    },
  };
}

function find<T extends Element = HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) throw new Error(`Not on screen: ${selector}`);
  return element;
}
const click = (selector: string) => {
  find(selector).dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true }));
};
const live = () => find("#live").textContent;
const heading = () => find("#checkpoint-title").textContent;
function type(selector: string, value: string, event: "input" | "change") {
  const field = find<HTMLInputElement | HTMLSelectElement>(selector);
  field.value = value;
  field.dispatchEvent(new dom.window.Event(event, { bubbles: true }));
}

const referenceTrail = (part: Part) => referenceValue(part) as { node: string; clue: string }[];

function fillPart(phase: string, part: Part) {
  const field = (key: string) => `[id="answer-${phase}-${part.id}-${key}"]`;
  const value = referenceValue(part);
  switch (part.type) {
    case "trail":
      click(`#tab-${part.view}`);
      click(`#node-${part.view}-${part.start}`);
      referenceTrail(part).forEach((hop, index) => {
        click(`#node-${part.view}-${hop.node}`);
        click(".node-detail .is-add");
        type(field(`clue-${String(index)}`), hop.clue, "change");
      });
      break;
    case "select":
    case "plan":
      for (const id of value as string[]) click(field(id));
      break;
    case "fields":
      for (const [id, text] of Object.entries(value as Record<string, string>))
        type(field(id), text, "input");
      break;
    case "match":
      for (const [id, option] of Object.entries(value as Record<string, string>))
        type(field(id), option, "change");
      break;
  }
}

function solve(checkpoint: Checkpoint) {
  for (const phase of ["check", "why"] as const) {
    for (const part of checkpoint[phase].parts) fillPart(phase, part);
    click("#submit");
  }
}

beforeEach(() => {
  open(memoryStorage());
});
afterEach(() => {
  dom.window.close();
  for (const [name, original] of originals)
    if (original) Object.defineProperty(globalThis, name, original);
    else Reflect.deleteProperty(globalThis, name);
});

describe("trace lab screen", () => {
  test.each([
    [first, "ja"],
    [first, "en"],
    [FIXTURE, "ja"],
    [FIXTURE, "en"],
  ] as const)("plays %p from data alone, through to the ending (%s)", (episode, lang) => {
    open(memoryStorage(), `?lang=${lang}`);
    click(`.episode-card:nth-of-type(${String(episodes.indexOf(episode) + 1)}) .primary`);
    expect(find("#view-title").textContent).toBe(episode.title[lang]);
    expect(document.querySelectorAll(".concept.is-now").length).toBeGreaterThan(0);
    click(".row .primary");
    for (const checkpoint of episode.checkpoints) {
      expect(heading()).toBe(checkpoint.title[lang]);
      expect(document.querySelector(".explanation")).toBeNull();
      click("#submit");
      expect(live()).toBe(COPY[lang].verdict.incomplete);
      solve(checkpoint);
      expect(find(".explanation").textContent).toContain(checkpoint.explanation.real[lang]);
      click("#next");
    }
    expect(heading()).toBe(COPY[lang].ending);
    expect(document.querySelectorAll(".concept.is-now")).toHaveLength(0);
    expect(document.querySelectorAll(".step.is-done")).toHaveLength(episode.checkpoints.length);
  });

  test("keeps every clue on a trail when they are chosen one after another", () => {
    const at = first.checkpoints.findIndex(({ check }) =>
      check.parts.some((part) => part.type === "trail" && referenceTrail(part).length > 1),
    );
    const checkpoint = first.checkpoints[at];
    const trail = checkpoint?.check.parts.find((part) => part.type === "trail");
    if (!checkpoint || !trail) throw new Error("No checkpoint asks for a trail of several hops");
    const storage = memoryStorage();
    open(storage, "?lang=ja&episode=s1e01");
    click(".row .primary");
    for (const earlier of first.checkpoints.slice(0, at)) {
      solve(earlier);
      click("#next");
    }
    const hops = referenceTrail(trail);
    click(`#tab-${trail.view}`);
    click(`#node-${trail.view}-${trail.start}`);
    for (const hop of hops) {
      click(`#node-${trail.view}-${hop.node}`);
      click(".node-detail .is-add");
    }
    const clue = (index: number) => `[id="answer-check-${trail.id}-clue-${String(index)}"]`;
    // 途中でグラフを押さず、選択欄だけを続けて選ぶ。
    hops.forEach((hop, index) => {
      type(clue(index), hop.clue, "change");
    });
    expect(document.activeElement?.id).toBe(find(clue(hops.length - 1)).id);
    // 画面の選択欄は選んだままに見えるので、保存された内容を読み込み直して比べる。
    open(storage, "?lang=ja&episode=s1e01");
    expect(hops.map((_, index) => find<HTMLSelectElement>(clue(index)).value)).toEqual(
      hops.map((hop) => hop.clue),
    );
  });

  test("keeps the draft, hints and place across a reload, and erases them on request", () => {
    const storage = memoryStorage();
    open(storage, "?lang=ja&episode=s1e01");
    click(".row .primary");
    const [checkpoint] = first.checkpoints;
    const [part] = checkpoint?.check.parts ?? [];
    if (!part) throw new Error("Episode 1 needs an answer part");
    fillPart("check", part);
    click("#hint");
    open(storage, "?lang=ja&episode=s1e01");
    expect(heading()).toBe(checkpoint?.title.ja ?? "");
    expect(document.querySelectorAll(".hints li")).toHaveLength(1);
    click("#submit");
    expect(find("#task-title").textContent).toBe(COPY.ja.stepWhy);

    open(storage);
    expect(find("progress").getAttribute("aria-label")).toContain("0か所");
    click("#reset");
    expect(storage).toHaveLength(1);
    click("#reset-yes");
    expect(storage).toHaveLength(0);
    expect(find(".episode-card .primary").textContent).toBe("第1話を始める");
  });

  test("switching language keeps the place and what was typed", () => {
    open(memoryStorage(), "?lang=ja&episode=s1e01");
    click(".row .primary");
    click("#hint");
    click("#en");
    expect(document.documentElement.lang).toBe("en");
    expect(heading()).toBe(first.checkpoints[0]?.title.en ?? "");
    expect(document.querySelectorAll(".hints li")).toHaveLength(1);
    expect(dom.window.location.search).toContain("lang=en");
  });

  test("the graph is operable from the keyboard and opens one address at a time", () => {
    open(memoryStorage(), "?lang=en&episode=s1e01");
    click(".row .primary");
    const nodes = () => [...document.querySelectorAll<SVGElement>(".node")];
    const press = (key: string) => {
      document.activeElement?.dispatchEvent(
        new dom.window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
      );
    };
    expect(nodes().map((node) => node.dataset.node)).toEqual(["HOT", "K0"]);
    expect(nodes().filter((node) => node.getAttribute("tabindex") === "0")).toHaveLength(1);
    find<SVGElement>('.node[tabindex="0"]').focus();
    press("ArrowRight");
    expect(document.activeElement?.id).toBe("node-btc-graph-K0");
    press("Enter");
    expect(nodes().map((node) => node.dataset.node)).toEqual(["HOT", "K0", "K1", "K2"]);
    expect(document.activeElement?.id).toBe("node-btc-graph-K0");
    expect(document.activeElement?.getAttribute("aria-pressed")).toBe("true");
    expect(find(".node-heading").textContent).toContain("bc1q-FAKE-k0");
    for (const node of nodes()) expect(node.getAttribute("aria-label")).not.toBeEmpty();
  });

  test("tells the reader when progress cannot be saved or read", () => {
    const damaged = memoryStorage();
    damaged.setItem("tenkacloud.trace-lab.v1", "{");
    open(damaged);
    expect(find(".notice").textContent).toBe(COPY.ja.damaged);
    open({
      ...memoryStorage(),
      getItem: () => {
        throw new Error("denied");
      },
    });
    expect(find(".notice").textContent).toBe(COPY.ja.blocked);
  });

  test("labels exercise data as fictional and past cases as real", () => {
    open(memoryStorage(), "?lang=ja");
    expect(find(".fiction-note").textContent).toContain(COPY.ja.fictional);
    expect(find(".unconfirmed").textContent).toContain(SEASON.unconfirmed.ja);
    click(".episode-card .primary");
    click(".row .primary");
    for (const checkpoint of first.checkpoints) {
      expect(find(".badge").textContent).toBe(COPY.ja.dataBadge);
      if (checkpoint.id === "defense") {
        click("#tab-cases");
        expect(find(".evidence-heading").textContent).toContain(COPY.ja.realBadge);
      }
      solve(checkpoint);
      click("#next");
    }
  });
});
