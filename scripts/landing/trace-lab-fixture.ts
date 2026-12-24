import type { Episode, Text } from "./trace-lab-format";

const t = (ja: string, en: string): Text => ({ ja, en });
const same = (text: string): Text => ({ ja: text, en: text });
const node = (id: string, layer: number, lane: number) => ({
  id,
  at: [layer, lane],
  kind: "address",
  address: `0x-FAKE-fixture-${id}`,
  facts: [],
});
const edge = (tx: string, from: string, to: string, amount: number) => ({
  tx,
  time: "T+00:01",
  from,
  to,
  amount,
  asset: "COIN",
});
const options = (count: number) =>
  Array.from({ length: count }, (_, index) => ({
    id: `o${index}`,
    cost: 1,
    covers: index === 0 ? ["goal"] : [],
    label: t(`候補${index}`, `Option ${index}`),
    detail: t(`説明${index}`, `Detail ${index}`),
  }));
const hints = [t("ヒント1", "Hint 1"), t("ヒント2", "Hint 2")];
const source = { publisher: "Example", title: "Fixture", url: "https://example.com/" };
const explanation = {
  body: [t("解説です。", "An explanation.")],
  real: t("実際の話です。", "A real story."),
  sources: [source],
};

/** 公開しない 2 つ目の話。画面と採点を変えずに、データだけで話を足せることを確かめる。 */
export const FIXTURE: Episode = {
  id: "s9e01",
  number: 2,
  title: t("試験用の話", "A fixture episode"),
  summary: t("公開しない話です。", "This one is not published."),
  briefing: [t("始まりです。", "It begins.")],
  checkpoints: [
    {
      id: "walk",
      viewpoint: "flow",
      time: "T+00:01",
      teaches: ["swap"],
      title: t("たどる", "Walk"),
      story: [t("たどってください。", "Follow it.")],
      views: [
        {
          id: "fixture-graph",
          kind: "graph",
          title: t("グラフ", "Graph"),
          unit: "COIN",
          digits: 0,
          start: ["A"],
          nodes: [node("A", 0, 1), node("B", 1, 0), node("C", 1, 2), node("D", 2, 2)],
          edges: [edge("TX-1", "A", "B", 3), edge("TX-2", "A", "C", 5), edge("TX-3", "C", "D", 5)],
        },
      ],
      check: {
        prompt: t("たどった道は？", "Which path?"),
        parts: [
          {
            id: "path",
            type: "trail",
            view: "fixture-graph",
            start: "A",
            clues: options(6),
            answer: [
              { node: "C", clues: ["o1"] },
              { node: "D", clues: ["o2"] },
            ],
          },
        ],
        hints,
      },
      why: {
        prompt: t("対応させてください。", "Match them."),
        parts: [
          {
            id: "pairs",
            type: "match",
            options: options(5),
            items: [
              { id: "x", label: same("X"), answer: "o3" },
              { id: "y", label: same("Y"), answer: "o4" },
              { id: "z", label: same("Z"), answer: "o0" },
            ],
          },
        ],
        hints,
      },
      explanation,
    },
    {
      id: "stop",
      viewpoint: "defense",
      time: "T+00:02",
      teaches: ["delegation"],
      title: t("止める", "Stop"),
      story: [t("止めてください。", "Stop it.")],
      views: [
        {
          id: "fixture-table",
          kind: "table",
          title: t("表", "Table"),
          columns: [t("名前", "Name"), t("値", "Value")],
          rows: [{ id: "r1", cells: [same("alpha"), same("1")] }],
        },
      ],
      check: {
        prompt: t("選んでください。", "Choose."),
        parts: [
          {
            id: "plan",
            type: "plan",
            budget: 1,
            goals: [{ id: "goal", label: t("目標", "Goal") }],
            options: options(8),
          },
        ],
        hints,
      },
      why: {
        prompt: t("書いてください。", "Write it."),
        parts: [
          {
            id: "read",
            type: "fields",
            fields: [
              {
                id: "value",
                kind: "number",
                label: t("値", "Value"),
                example: t("例：2", "e.g. 2"),
                accept: [],
                candidates: [],
                answer: 1,
              },
            ],
          },
        ],
        hints,
      },
      explanation,
    },
  ],
  ending: [t("終わりです。", "The end.")],
};
