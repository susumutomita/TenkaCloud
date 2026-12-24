import { fill } from "./copy.js?v=aac25d202e";
import { box, button, element, svg } from "./dom.js?v=aac25d202e";
import { conceptLayers } from "./engine.js?v=aac25d202e";

function drawLinks(canvas, nodes, concepts, picked) {
  const frame = canvas.getBoundingClientRect();
  const place = (id) => {
    const rect = nodes.get(id).getBoundingClientRect();
    return {
      left: rect.left - frame.left,
      right: rect.right - frame.left,
      top: rect.top - frame.top,
      bottom: rect.bottom - frame.top,
      x: rect.left - frame.left + rect.width / 2,
      y: rect.top - frame.top + rect.height / 2,
    };
  };
  // 縦に積む狭い画面では線が重なって読めないので、選んだ項目の線だけを引く。
  const stacked = getComputedStyle(canvas.parentElement).flexDirection === "column";
  canvas.setAttribute("viewBox", `0 0 ${frame.width} ${frame.height}`);
  canvas.replaceChildren(
    ...concepts.flatMap((concept) =>
      concept.requires.flatMap((prior) => {
        const strong = picked === concept.id || picked === prior;
        if (stacked && !strong) return [];
        const from = place(prior);
        const to = place(concept.id);
        const across = to.left >= from.right;
        const middle = across ? (from.right + to.left) / 2 : (from.bottom + to.top) / 2;
        const path = across
          ? `M${from.right} ${from.y}C${middle} ${from.y} ${middle} ${to.y} ${to.left} ${to.y}`
          : `M${from.x} ${from.bottom}C${from.x} ${middle} ${to.x} ${middle} ${to.x} ${to.top}`;
        return [svg("path", { d: path, class: strong ? "map-link is-strong" : "map-link" })];
      }),
    ),
  );
}

/** 概念の並びは前提から決める。データに座標は持たせない。 */
export function knowledgeMap(concepts, statuses, { copy, lang }) {
  const layers = conceptLayers(concepts);
  const columns = [];
  for (const concept of concepts) {
    const layer = layers.get(concept.id);
    columns[layer] = [...(columns[layer] ?? []), concept];
  }
  const nodes = new Map();
  const canvas = svg("svg", { class: "map-links", "aria-hidden": "true" });
  const board = box("map-board", canvas);
  const detail = box("map-detail");
  detail.setAttribute("aria-live", "polite");
  let picked = null;

  function show(concept) {
    picked = concept.id;
    for (const [id, node] of nodes) node.setAttribute("aria-pressed", String(id === picked));
    const names = concept.requires
      .map((id) => concepts.find((entry) => entry.id === id).title[lang])
      .join(lang === "ja" ? "、" : ", ");
    detail.replaceChildren(
      element("strong", concept.title[lang]),
      element("p", concept.summary[lang]),
      element("p", names ? fill(copy.requires, { names }) : copy.requiresNone, "quiet"),
    );
    drawLinks(canvas, nodes, concepts, picked);
  }

  for (const column of columns) {
    const list = element("ul", undefined, "map-layer");
    for (const concept of column) {
      const status = statuses.get(concept.id);
      const node = button("", () => show(concept), `concept is-${status}`);
      node.setAttribute("aria-pressed", "false");
      node.append(
        element("span", copy.status[status], "concept-status"),
        element("span", concept.title[lang], "concept-title"),
      );
      nodes.set(concept.id, node);
      const item = element("li");
      item.append(node);
      list.append(item);
    }
    board.append(list);
  }
  // 文字の折り返しで高さが変わるたびに、線の端を引き直す。
  new ResizeObserver(() => drawLinks(canvas, nodes, concepts, picked)).observe(board);
  return box("knowledge-map", board, detail);
}
