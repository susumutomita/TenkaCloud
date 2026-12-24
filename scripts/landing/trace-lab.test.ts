import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { CONCEPTS } from "../../landing/trace-lab/concepts.js";
import { COPY, chooseLanguage, fill } from "../../landing/trace-lab/copy.js";
import {
  answerSpace,
  conceptLayers,
  conceptStatus,
  currentCheckpoint,
  emptyProgress,
  grade,
  isComplete,
  normalizeText,
  PHASES,
  parseAmount,
  parseProgress,
  recordOf,
  saveDraft,
  statusOf,
  submit,
  takeHint,
} from "../../landing/trace-lab/engine.js";
import { EPISODES } from "../../landing/trace-lab/episodes/index.js";
import { SEASON } from "../../landing/trace-lab/season.js";
import { openStore, STORE_KEY } from "../../landing/trace-lab/store.js";
import { cloudMasterFiles, cloudMasterVersion, stampCloudMasterFile } from "./stamp-asset-versions";
import { FIXTURE } from "./trace-lab-fixture";
import {
  type Checkpoint,
  type Episode,
  episodeProblems,
  type Graph,
  type Part,
  planAnswers,
  referenceAnswer,
} from "./trace-lab-format";

const root = join(import.meta.dir, "../..");
const lab = join(root, "landing/trace-lab");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const files = cloudMasterFiles(lab);
const conceptIds: string[] = CONCEPTS.map((concept: { id: string }) => concept.id);
const [first]: Episode[] = EPISODES;
if (!first) throw new Error("Episode 1 is missing");

const checkpointOf = (id: string): Checkpoint => {
  const checkpoint = first.checkpoints.find((entry) => entry.id === id);
  if (!checkpoint) throw new Error(`Unknown checkpoint: ${id}`);
  return checkpoint;
};
const graphIn = (id: string): Graph => {
  const graph = checkpointOf(id).views.find((view) => view.kind === "graph");
  if (graph?.kind !== "graph") throw new Error(`${id} has no graph`);
  return graph;
};
const partOf = (id: string, phase: "check" | "why"): Part => {
  const [part] = checkpointOf(id)[phase].parts;
  if (!part) throw new Error(`${id} has no answer part`);
  return part;
};
const sum = (numbers: number[]) => numbers.reduce((total, value) => total + value, 0);
const cloned = (episode: Episode) =>
  JSON.parse(JSON.stringify(episode), (_key, value) => value) as Episode;

function solve(progress: unknown, episode: Episode, checkpoint: Checkpoint) {
  return PHASES.reduce(
    (state: unknown, phase: "check" | "why") =>
      submit(state, episode, checkpoint.id, referenceAnswer(checkpoint[phase])).progress,
    progress,
  );
}
const solveAll = (episode: Episode) =>
  episode.checkpoints.reduce(
    (state: unknown, checkpoint) => solve(state, episode, checkpoint),
    emptyProgress(),
  );

describe("episode data", () => {
  test("every published episode and the unpublished fixture satisfy the same format", () => {
    for (const episode of [...EPISODES, FIXTURE])
      expect(episodeProblems(episode, conceptIds)).toEqual([]);
    expect(new Set(EPISODES.map((episode: Episode) => episode.id)).size).toBe(EPISODES.length);
  });

  test("the format check names what is missing or unsafe", () => {
    const broken = cloned(FIXTURE);
    const [walk, stop] = broken.checkpoints;
    if (!walk || !stop) throw new Error("fixture changed");
    Object.assign(walk.title, { en: "日本語" });
    Object.assign(walk.story[0] ?? {}, { ja: "evil.com を見る" });
    Object.assign(walk, { teaches: ["unknown-concept"] });
    const [graph] = walk.views;
    if (graph?.kind !== "graph") throw new Error("fixture changed");
    Object.assign(graph.nodes[0] ?? {}, { address: "0x1234" });
    Object.assign(graph.nodes[3] ?? {}, { at: [2, 1] });
    Object.assign(graph, {
      edges: [...graph.edges, { ...graph.edges[0], from: "A", to: "D" }],
    });
    Object.assign(graph.nodes[2] ?? {}, { at: [1, 1] });
    Object.assign(stop.why, { hints: [], parts: [] });
    Object.assign(stop.explanation, { sources: [] });
    const problems = episodeProblems(broken, conceptIds).join("\n");
    for (const expected of [
      "英語に日本語が残っている",
      "実在しうるドメイン",
      "知らない概念 unknown-concept",
      "架空と分からないアドレス 0x1234",
      "A→D が C に重なる",
      "候補が少なすぎる",
      "ヒントは 2 つ以上必要",
      "出典がない",
    ])
      expect(problems).toContain(expected);
  });

  test("adding an episode needs only data: the engine and screens name no episode", () => {
    for (const [name, source] of Object.entries(files)) {
      if (name.startsWith("episodes/")) continue;
      expect(source, name).not.toMatch(/s\d+e\d+/);
      for (const { id } of first.checkpoints) expect(source, name).not.toContain(`id === "${id}"`);
    }
    const progress = solveAll(FIXTURE);
    expect(isComplete(progress, FIXTURE)).toBe(true);
    expect(isComplete(progress, first)).toBe(false);
  });
});

describe("episode 1", () => {
  test("covers the four viewpoints and ends with prevention", () => {
    const viewpoints = first.checkpoints.map((checkpoint) => checkpoint.viewpoint);
    expect(new Set(viewpoints)).toEqual(new Set(["flow", "contract", "infrastructure", "defense"]));
    expect(viewpoints.at(-1)).toBe("defense");
  });

  test("Bitcoin-type transfers balance with one fixed fee", () => {
    const { nodes, edges } = graphIn("peel");
    for (const { id } of nodes) {
      const spent = edges.filter((edge) => edge.from === id);
      const received = edges.filter((edge) => edge.to === id);
      if (spent.length === 0 || received.length === 0) continue;
      const fee = sum(received.map((edge) => edge.amount)) - sum(spent.map((edge) => edge.amount));
      expect(fee, id).toBeCloseTo(0.0001, 8);
    }
  });

  test("stablecoin transfers agree between the logs, the graph and the answers", () => {
    const { edges } = graphIn("cluster");
    const total = (from: string | null, to: string | null) =>
      sum(
        edges
          .filter((edge) => edge.asset === "KUSD")
          .filter((edge) => (!from || edge.from === from) && (!to || edge.to === to))
          .map((edge) => edge.amount),
      );
    expect(total("HOT", "D0")).toBe(6_000_000);
    expect(total("D0", null)).toBe(6_000_000);
    expect(total(null, "C0")).toBe(4_425_000);
    expect(total(null, "W4") - total("W4", null)).toBe(680_000);
    expect(9_000_000 - total("HOT", "D0")).toBe(3_000_000);
  });

  test("the bridge log follows the code: source chain, running number and 0.05% fee", () => {
    const rows = (id: string) => {
      const view = checkpointOf("bridge").views.find((entry) => entry.id === id);
      if (view?.kind !== "table") throw new Error(`${id} is not a table`);
      return view.rows.map((row) => (row.cells ?? []).map((cell) => cell.en));
    };
    const amount = (text: string | undefined) => parseAmount(text) as number;
    const released = new Map(rows("released").map(([id, , to, paid]) => [id, { to, paid }]));
    const fromC0 = rows("locked").filter(([, , sender]) => sender === "C0");
    const arrived = fromC0.map(([nonce, , , locked]) => {
      const match = released.get(String(2_000_000 + Number(nonce)));
      expect(amount(match?.paid)).toBeCloseTo(amount(locked) * 0.9995, 10);
      return { to: match?.to, paid: amount(match?.paid) };
    });
    expect(sum(fromC0.map(([, , , locked]) => amount(locked)))).toBe(4_425_000);
    expect(sum(arrived.map((entry) => entry.paid))).toBe(4_422_787.5);
    expect(arrived.map((entry) => entry.to)).toEqual(["E2", "E5", "E6"]);
    const { edges } = graphIn("bridge");
    expect(sum(edges.filter((edge) => edge.to === "G0").map((edge) => edge.amount))).toBe(
      4_422_787.5,
    );
  });

  test("only one plan covers all five stages within the budget", () => {
    const plan = partOf("defense", "check");
    if (plan.type !== "plan") throw new Error("defense must be a plan");
    expect(planAnswers(plan)).toEqual([
      ["sandbox", "signer-check", "allowance-watch", "freeze-desk", "hop-tracing"],
    ]);
  });

  test("ATT&CK techniques link to their own MITRE page", () => {
    const part = partOf("intrusion", "why");
    if (part.type !== "match") throw new Error("intrusion must be a match");
    for (const option of part.options as { id: string; url?: string }[])
      expect(option.url).toBe(
        `https://attack.mitre.org/techniques/${option.id.replace(".", "/")}/`,
      );
  });

  test("teaches with sources and says what could not be confirmed", () => {
    for (const fact of SEASON.facts as { sources: { url: string }[] }[]) {
      expect(fact.sources.length).toBeGreaterThan(0);
      for (const source of fact.sources) expect(source.url).toStartWith("https://");
    }
    expect(SEASON.unconfirmed.ja).toContain("確認できませんでした");
    expect(SEASON.unconfirmed.en).toContain("could not confirm");
  });
});

describe("grading", () => {
  test.each(first.checkpoints.map((checkpoint) => [checkpoint.id, checkpoint] as const))(
    "%s cannot be passed by trying a few choices",
    (_id, checkpoint) => {
      for (const phase of PHASES)
        expect(answerSpace(checkpoint, phase)).toBeGreaterThanOrEqual(100);
    },
  );

  test("a trail needs both the right hops and the right clue at each hop", () => {
    const peel = checkpointOf("peel");
    const part = partOf("peel", "check");
    if (part.type !== "trail") throw new Error("peel must be a trail");
    const hops = part.answer.map((hop) => ({ node: hop.node, clue: hop.clues[0] }));
    const answer = (value: unknown) => grade(peel, "check", { [part.id]: value });
    expect(answer(hops)).toEqual({ ok: true, reason: "correct" });
    expect(answer(hops.slice(0, -1)).reason).toBe("mismatch");
    expect(answer(hops.map((hop) => ({ ...hop, clue: "" }))).reason).toBe("incomplete");
    const largest = answer(hops.map((hop) => ({ ...hop, clue: "largest" })));
    expect(largest).toMatchObject({ ok: false, reason: "mismatch" });
    expect(largest.note.ja).not.toBeEmpty();
  });

  test("a wrong answer never reveals which part is wrong", () => {
    const intrusion = checkpointOf("intrusion");
    const right = referenceAnswer(intrusion.check);
    const [part] = intrusion.check.parts;
    const wrong = grade(intrusion, "check", {
      ...right,
      [part?.id ?? ""]: { ...(right[part?.id ?? ""] as object), token: "backup-bot" },
    });
    expect(wrong).toEqual({ ok: false, reason: "mismatch", note: null });
  });

  test("a plan over the budget is refused even when it covers everything", () => {
    const defense = checkpointOf("defense");
    const part = partOf("defense", "check");
    if (part.type !== "plan") throw new Error("defense must be a plan");
    const all = part.options.map((option) => option.id);
    expect(grade(defense, "check", { [part.id]: all }).reason).toBe("over-budget");
  });

  test("accepts the ways people type names and amounts", () => {
    expect(normalizeText(" ｓｉｇｎ－ｈｅｌｐｅｒ ")).toBe("sign-helper");
    expect(normalizeText("transferFrom()")).toBe("transferfrom");
    expect(parseAmount("４，４２２，７８７．５ KUSD")).toBe(4_422_787.5);
    for (const text of ["", "abc", "-5", "1.2.3"]) expect(parseAmount(text)).toBeNaN();
  });
});

describe("progress", () => {
  const [one, two] = first.checkpoints;
  if (!one || !two) throw new Error("Episode 1 needs two checkpoints");

  test("a later checkpoint stays locked until both steps before it are done", () => {
    const start = emptyProgress();
    expect(statusOf(start, first, two.id)).toBe("locked");
    const skipped = submit(start, first, two.id, referenceAnswer(two.check));
    expect(skipped).toEqual({ progress: start, verdict: { ok: false, reason: "locked" } });
    const half = submit(start, first, one.id, referenceAnswer(one.check)).progress;
    expect(recordOf(half, first, one.id).phase).toBe("why");
    expect(statusOf(half, first, two.id)).toBe("locked");
    expect(statusOf(solve(start, first, one), first, two.id)).toBe("current");
  });

  test("counts misses, but not empty answers, and stops hints at the last one", () => {
    const empty = submit(emptyProgress(), first, one.id, {}).progress;
    expect(recordOf(empty, first, one.id).tries.check).toBe(0);
    let progress = empty;
    for (let count = 0; count < 9; count += 1) progress = takeHint(progress, first, one.id);
    expect(recordOf(progress, first, one.id).hints.check).toBe(one.check.hints.length);
  });

  test("a saved record survives a round trip and a damaged one is reported", () => {
    const memory = new Map<string, string>();
    const storage = {
      getItem: (key: string) => memory.get(key) ?? null,
      setItem: (key: string, value: string) => memory.set(key, value),
      removeItem: (key: string) => memory.delete(key),
    };
    const store = openStore(storage);
    store.save(saveDraft(store.progress, first, one.id, { main: [{ node: "K2", clue: "round" }] }));
    const again = openStore(storage);
    expect(again.problem).toBeNull();
    expect(again.progress).toEqual(store.progress);
    again.reset();
    expect(memory.has(STORE_KEY)).toBe(false);
    expect(again.progress).toEqual(emptyProgress());
    for (const damaged of ["{", "[]", '{"version":2,"episodes":{}}']) {
      expect(parseProgress(damaged)).toBeNull();
      memory.set(STORE_KEY, damaged);
      expect(openStore(storage).problem).toBe("damaged");
    }
  });

  test("a browser that refuses storage is reported, and play continues in memory", () => {
    const refuse = () => {
      throw new Error("denied");
    };
    const store = openStore({ getItem: refuse, setItem: refuse, removeItem: refuse });
    expect(store.problem).toBe("blocked");
    store.save(solve(store.progress, first, one));
    expect(currentCheckpoint(store.progress, first)?.id).toBe(two.id);
  });
});

describe("knowledge map", () => {
  test("is a DAG whose arrows always point to a later column", () => {
    const layers: Map<string, number> = conceptLayers(CONCEPTS);
    for (const { id, requires } of CONCEPTS as { id: string; requires: string[] }[])
      for (const prior of requires)
        expect(layers.get(prior) ?? Number.NaN).toBeLessThan(layers.get(id) ?? Number.NaN);
    const loop = [
      { id: "a", requires: ["b"] },
      { id: "b", requires: ["a"] },
    ];
    expect(() => conceptLayers(loop)).toThrow("Concept cycle");
    expect(() => conceptLayers([{ id: "a", requires: ["missing"] }])).toThrow("Unknown concept");
  });

  test("moves from now to done, and shows what can be learned next", () => {
    const taught = first.checkpoints.flatMap((checkpoint) => checkpoint.teaches);
    const count = (progress: unknown) => {
      const statuses: string[] = [...conceptStatus(CONCEPTS, EPISODES, progress, first).values()];
      return Object.fromEntries(
        ["done", "now", "next"].map((name) => [
          name,
          statuses.filter((status) => status === name).length,
        ]),
      );
    };
    const next = conceptIds.length - taught.length;
    expect(next).toBeGreaterThan(0);
    expect(count(emptyProgress())).toEqual({ done: 0, now: taught.length, next });
    expect(count(solveAll(first))).toEqual({ done: taught.length, now: 0, next });
  });
});

describe("static page", () => {
  const html = read("landing/trace-lab/index.html");

  test("loads only its own files, sends nothing and never parses text as HTML", () => {
    const policy = /Content-Security-Policy" content="([^"]+)"/.exec(html)?.[1] ?? "";
    for (const rule of ["default-src 'none'", "script-src 'self'", "connect-src 'none'"])
      expect(policy).toContain(rule);
    expect(html).not.toMatch(/<script(?![^>]*src=)/);
    expect(html).not.toContain("style=");
    const forbidden =
      /innerHTML|insertAdjacentHTML|fetch\(|XMLHttpRequest|sendBeacon|eval\(|url\((?!#)/;
    for (const [name, source] of Object.entries(files))
      expect(forbidden.exec(source)?.[0], name).toBeUndefined();
  });

  test("the whole module graph carries one content hash", () => {
    const version = cloudMasterVersion(files);
    expect(html).toContain(`./main.js?v=${version}`);
    expect(html).toContain(`./lab.css?v=${version}`);
    for (const [name, source] of Object.entries({ ...files, "index.html": html }))
      expect(stampCloudMasterFile(source, name, files, version), name).toBe(source);
  });

  test("both languages have the same messages and placeholders", () => {
    const shape = (value: unknown, path = ""): string[] =>
      typeof value === "string"
        ? [`${path} ${[...value.matchAll(/\{\w+\}/g)].map(String).sort().join()}`]
        : Object.entries(value as object).flatMap(([key, entry]) => shape(entry, `${path}.${key}`));
    expect(shape(COPY.en)).toEqual(shape(COPY.ja));
    expect(shape(COPY.ja).length).toBeGreaterThan(80);
    expect(chooseLanguage("?lang=en")).toBe("en");
    expect(chooseLanguage("?lang=xx", ["en-US"])).toBe("en");
    expect(chooseLanguage("")).toBe("ja");
    expect(() => fill("{count}", {})).toThrow("Missing message value");
  });

  test("respects reduced motion and explains itself in both READMEs", () => {
    expect(files["lab.css"]).toContain("prefers-reduced-motion: reduce");
    for (const name of ["README.md", "README.ja.md"]) {
      const text = read(`landing/trace-lab/${name}`);
      expect(text).toContain("episodes/index.js");
      expect(text).toContain("bun run stamp:landing-assets");
      expect(text).toContain("trace-lab-format.ts");
    }
  });
});
