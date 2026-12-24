import {
  answerSpace,
  emptyValue,
  grade,
  graphOf,
  outgoing,
  PHASES,
  revealedNodes,
} from "../../landing/trace-lab/engine.js";
import { edgeCurve, layoutGraph, RADIUS } from "../../landing/trace-lab/graph.js";

export interface Text {
  readonly ja: string;
  readonly en: string;
}
interface Source {
  readonly publisher: string;
  readonly title: string;
  readonly url: string;
}
interface GraphNode {
  readonly id: string;
  readonly at: readonly number[];
  readonly kind: string;
  readonly address: string;
  readonly facts: readonly { readonly label: Text; readonly value: Text }[];
}
interface GraphEdge {
  readonly tx: string;
  readonly time: string;
  readonly from: string;
  readonly to: string;
  readonly amount: number;
  readonly asset: string;
}
export interface Graph {
  readonly id: string;
  readonly kind: "graph";
  readonly title: Text;
  readonly digits: number;
  readonly unit: string;
  readonly open?: boolean;
  readonly start?: readonly string[];
  readonly nodes: readonly GraphNode[];
  readonly edges: readonly GraphEdge[];
}
interface Table {
  readonly id: string;
  readonly kind: "table";
  readonly title: Text;
  readonly columns: readonly Text[];
  readonly rows: readonly {
    readonly id?: string;
    readonly cells?: readonly Text[];
    readonly note?: Text;
  }[];
}
interface OtherView {
  readonly id: string;
  readonly kind: "code" | "terms" | "cards";
  readonly title: Text;
}
interface Option {
  readonly id: string;
  readonly label: Text;
  readonly detail?: Text;
  readonly cost: number;
  readonly covers: readonly string[];
}
interface Field {
  readonly id: string;
  readonly kind: "text" | "number";
  readonly label: Text;
  readonly example: Text;
  readonly accept: readonly string[];
  readonly candidates: readonly string[];
  readonly answer: number;
}
export type Part = { readonly id: string } & (
  | {
      readonly type: "trail";
      readonly view: string;
      readonly start: string;
      readonly clues: readonly { readonly id: string }[];
      readonly answer: readonly { readonly node: string; readonly clues: readonly string[] }[];
    }
  | {
      readonly type: "select";
      readonly options: readonly Option[];
      readonly answer: readonly string[];
    }
  | { readonly type: "fields"; readonly fields: readonly Field[] }
  | {
      readonly type: "match";
      readonly options: readonly Option[];
      readonly items: readonly {
        readonly id: string;
        readonly label: Text;
        readonly answer: string;
      }[];
    }
  | {
      readonly type: "plan";
      readonly options: readonly Option[];
      readonly goals: readonly { readonly id: string; readonly label: Text }[];
      readonly budget: number;
    }
);
interface Step {
  readonly prompt: Text;
  readonly parts: readonly Part[];
  readonly hints: readonly Text[];
  readonly mistakes?: readonly { readonly when: string; readonly say: Text }[];
}
export interface Checkpoint {
  readonly id: string;
  readonly viewpoint: string;
  readonly time: string;
  readonly teaches: readonly string[];
  readonly title: Text;
  readonly story: readonly Text[];
  readonly views: readonly (Graph | Table | OtherView)[];
  readonly check: Step;
  readonly why: Step;
  readonly explanation: {
    readonly body: readonly Text[];
    readonly real: Text;
    readonly sources: readonly Source[];
  };
}
export interface Episode {
  readonly id: string;
  readonly number: number;
  readonly title: Text;
  readonly summary: Text;
  readonly briefing: readonly Text[];
  readonly checkpoints: readonly Checkpoint[];
  readonly ending: readonly Text[];
}

const VIEWPOINTS = ["flow", "contract", "infrastructure", "defense"];
const JAPANESE = /[぀-ヿ㐀-鿿]/;
const REAL_DOMAIN = /\b[a-z0-9-]+\.(?:com|net|org|io|jp|co|app|dev|xyz|finance|exchange)\b/i;
// 候補が少ない問題は当てずっぽうで通ってしまう。1 回で通る確率を 1% 以下に保つ。
const MINIMUM_SPACE = 100;

const repeated = (ids: readonly string[]) => ids.filter((id, index) => ids.indexOf(id) !== index);

/** 正解の組み合わせ。plan は条件を満たす組を総当たりで探す。 */
export function referenceValue(part: Part): unknown {
  switch (part.type) {
    case "trail":
      return part.answer.map((hop) => ({ node: hop.node, clue: hop.clues[0] }));
    case "select":
      return part.answer;
    case "fields":
      return Object.fromEntries(
        part.fields.map((field) => [
          field.id,
          field.kind === "number" ? field.answer.toLocaleString("en-US") : field.accept[0],
        ]),
      );
    case "match":
      return Object.fromEntries(part.items.map((item) => [item.id, item.answer]));
    case "plan":
      return planAnswers(part)[0] ?? [];
  }
}

export function planAnswers(part: Extract<Part, { type: "plan" }>): string[][] {
  const sets = Array.from({ length: 2 ** part.options.length }, (_, mask) =>
    part.options.filter((_option, index) => Math.floor(mask / 2 ** index) % 2 === 1),
  );
  return sets
    .filter((set) => set.reduce((total, option) => total + option.cost, 0) <= part.budget)
    .filter((set) =>
      part.goals.every((goal) => set.some((option) => option.covers.includes(goal.id))),
    )
    .map((set) => set.map((option) => option.id));
}

export const referenceAnswer = (step: Step) =>
  Object.fromEntries(step.parts.map((part) => [part.id, referenceValue(part)]));

function textProblems(value: unknown, path: string): string[] {
  if (typeof value !== "object" || value === null) return [];
  if ("ja" in value || "en" in value) {
    const { ja, en } = value as Partial<Text>;
    if (!ja?.trim() || !en?.trim()) return [`${path}: 日本語と英語の両方が必要`];
    return [
      ...(JAPANESE.test(en) ? [`${path}: 英語に日本語が残っている`] : []),
      ...([ja, en].some((text) => REAL_DOMAIN.test(text)) ? [`${path}: 実在しうるドメイン`] : []),
    ];
  }
  return Object.entries(value)
    .filter(([key]) => key !== "sources")
    .flatMap(([key, entry]) => textProblems(entry, `${path}.${key}`));
}

function sourceProblems(sources: readonly Source[], path: string): string[] {
  if (sources.length === 0) return [`${path}: 出典がない`];
  return sources
    .filter((source) => !source.publisher || !source.title || !source.url.startsWith("https://"))
    .map((source) => `${path}: 出典の形が違う ${source.url}`);
}

function hasCycle(graph: Graph): boolean {
  const visit = (id: string, path: readonly string[]): boolean =>
    path.includes(id) ||
    outgoing(graph, id).some((edge: GraphEdge) => visit(edge.to, [...path, id]));
  return graph.nodes.some((node) => visit(node.id, []));
}

/** 線がほかのアドレスの裏を通ると、つながっているように見える。 */
function coveredNodes(graph: Graph, portrait: boolean): string[] {
  const { points } = layoutGraph(graph, portrait);
  const steps = Array.from({ length: 51 }, (_, index) => index / 50);
  return graph.edges.flatMap((edge) => {
    const { start, bend, end } = edgeCurve(points.get(edge.from), points.get(edge.to), portrait);
    const along = (axis: "x" | "y", at: number) =>
      (1 - at) ** 2 * start[axis] + 2 * at * (1 - at) * bend[axis] + at ** 2 * end[axis];
    return graph.nodes
      .filter((node) => node.id !== edge.from && node.id !== edge.to)
      .filter((node) => {
        const point = points.get(node.id);
        return steps.some(
          (at) => Math.hypot(along("x", at) - point.x, along("y", at) - point.y) < RADIUS + 2,
        );
      })
      .map((node) => `${edge.from}→${edge.to} が ${node.id} に重なる`);
  });
}

function graphProblems(graph: Graph): string[] {
  const ids = graph.nodes.map((node) => node.id);
  const unknown = graph.edges
    .flatMap((edge) => [edge.from, edge.to])
    .concat(graph.start ?? [])
    .filter((id) => !ids.includes(id));
  if (unknown.length > 0) return unknown.map((id) => `知らないアドレス ${id}`);
  if (hasCycle(graph)) return ["送金が輪になっている"];
  const reachable = revealedNodes(graph, new Set(ids));
  return [
    ...repeated(ids).map((id) => `アドレスが重複 ${id}`),
    ...ids.filter((id) => !reachable.has(id)).map((id) => `出発点からたどれない ${id}`),
    ...graph.nodes
      .filter((node) => !node.address.includes("FAKE"))
      .map((node) => `架空と分からないアドレス ${node.address}`),
    ...[true, false].flatMap((portrait) => coveredNodes(graph, portrait)),
  ];
}

function tableProblems(table: Table): string[] {
  return table.rows
    .filter((row) => !row.note && row.cells?.length !== table.columns.length)
    .map(() => "列の数が合わない行がある");
}

function viewProblems(checkpoint: Checkpoint): string[] {
  return [
    ...repeated(checkpoint.views.map((view) => view.id)).map((id) => `証拠の id が重複 ${id}`),
    ...checkpoint.views.flatMap((view) => {
      if (view.kind === "graph") return graphProblems(view);
      return view.kind === "table" ? tableProblems(view) : [];
    }),
  ];
}

/** ヒントの言葉（mistakes）が、起こりうる回答を指しているか。 */
function possibleTokens(checkpoint: Checkpoint, part: Part): string[] {
  switch (part.type) {
    case "trail":
      return [
        ...graphOf(checkpoint, part.view).nodes.map((node: GraphNode) => node.id),
        ...part.clues.map((clue) => `clue:${clue.id}`),
      ];
    case "select":
    case "plan":
      return part.options.map((option) => option.id);
    case "match":
      return part.items.flatMap((item) => part.options.map((option) => `${item.id}=${option.id}`));
    case "fields":
      return part.fields
        .filter((field) => field.kind === "text")
        .flatMap((field) => field.candidates.map((text) => `${field.id}=${text.toLowerCase()}`));
  }
}

function mistakeProblems(checkpoint: Checkpoint, step: Step): string[] {
  const tokens = step.parts.flatMap((part) => possibleTokens(checkpoint, part));
  const numbers = step.parts.flatMap((part) =>
    part.type === "fields" ? part.fields.filter((field) => field.kind === "number") : [],
  );
  return (step.mistakes ?? [])
    .map((mistake) => mistake.when)
    .filter((when) => !tokens.includes(when))
    .filter((when) => !numbers.some((field) => new RegExp(`^${field.id}=[\\d.]+$`).test(when)))
    .map((when) => `起こりえない回答へのひとこと ${when}`);
}

function stepProblems(checkpoint: Checkpoint, phase: "check" | "why"): string[] {
  const step = checkpoint[phase];
  const space = answerSpace(checkpoint, phase);
  const blank = Object.fromEntries(step.parts.map((part) => [part.id, emptyValue(part)]));
  return [
    ...(space < MINIMUM_SPACE ? [`候補が少なすぎる (${space})`] : []),
    ...(grade(checkpoint, phase, referenceAnswer(step)).ok ? [] : ["用意した正解が通らない"]),
    ...(grade(checkpoint, phase, blank).ok ? ["空の回答が通る"] : []),
    ...(step.hints.length < 2 ? ["ヒントは 2 つ以上必要"] : []),
    ...mistakeProblems(checkpoint, step),
  ].map((problem) => `${phase}: ${problem}`);
}

function checkpointProblems(checkpoint: Checkpoint, concepts: readonly string[]): string[] {
  return [
    ...(VIEWPOINTS.includes(checkpoint.viewpoint) ? [] : ["知らない観点"]),
    ...(checkpoint.teaches.length > 0 ? [] : ["学ぶ概念がない"]),
    ...checkpoint.teaches.filter((id) => !concepts.includes(id)).map((id) => `知らない概念 ${id}`),
    ...viewProblems(checkpoint),
    ...PHASES.flatMap((phase: "check" | "why") => stepProblems(checkpoint, phase)),
    ...sourceProblems(checkpoint.explanation.sources, "explanation"),
  ].map((problem) => `${checkpoint.id}: ${problem}`);
}

/** エピソードのデータだけを見て、足りないところを全部挙げる。空なら公開できる形。 */
export function episodeProblems(episode: Episode, concepts: readonly string[]): string[] {
  return [
    ...(/^s\d+e\d{2}$/.test(episode.id) ? [] : [`${episode.id}: id は s1e01 の形にする`]),
    ...repeated(episode.checkpoints.map((checkpoint) => checkpoint.id)).map(
      (id) => `チェックポイントの id が重複 ${id}`,
    ),
    ...textProblems(episode, episode.id),
    ...episode.checkpoints.flatMap((checkpoint) => checkpointProblems(checkpoint, concepts)),
  ];
}
