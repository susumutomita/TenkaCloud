import { box, button, element, svg } from "./dom.js?v=0d74c17a86";
import { isOpened, outgoing, revealedNodes } from "./engine.js?v=0d74c17a86";
import { dataTable } from "./evidence.js?v=0d74c17a86";

export const RADIUS = 18;
const ARROWS = {
  ArrowRight: [1, 0],
  ArrowLeft: [-1, 0],
  ArrowDown: [0, 1],
  ArrowUp: [0, -1],
};

export const formatAmount = (graph, edge) =>
  `${edge.amount.toLocaleString("en-US", {
    minimumFractionDigits: edge.asset === graph.unit && graph.digits === 4 ? 4 : 0,
    maximumFractionDigits: 4,
  })} ${edge.asset}`;

/** 縦長の画面では上から下へ、横長では左から右へ流す。データの at は [流れの順, 並び順]。 */
export function layoutGraph(graph, portrait) {
  const lanes = Math.max(...graph.nodes.map((node) => node.at[1])) + 1;
  const layers = Math.max(...graph.nodes.map((node) => node.at[0]));
  const size = portrait
    ? { width: 344, height: 44 + layers * 78 + 48 }
    : { width: 780, height: 48 + (lanes - 1) * 72 + 54 };
  const laneStep = size.width / lanes;
  const layerStep = (size.width - 110) / Math.max(1, layers);
  const points = new Map(
    graph.nodes.map(({ id, at: [layer, lane] }) => [
      id,
      portrait
        ? { x: laneStep * (lane + 0.5), y: 40 + layer * 78 }
        : { x: 50 + layer * layerStep, y: 44 + lane * 72 },
    ]),
  );
  return { ...size, laneStep, points };
}

/** 線の始点・曲げる点・終点。まっすぐな線は、曲げる点を中点に置く。 */
export function edgeCurve(from, to, portrait) {
  const sameLayer = portrait ? from.y === to.y : from.x === to.x;
  const length = Math.hypot(to.x - from.x, to.y - from.y) || 1;
  // 矢印の先が丸の縁で止まるように、両端を半径の分だけ縮める。
  const cut = (point, sign, extra) => ({
    x: point.x + (sign * (RADIUS + extra) * (to.x - from.x)) / length,
    y: point.y + (sign * (RADIUS + extra) * (to.y - from.y)) / length,
  });
  const middle = { x: (from.x + to.x) / 2, y: (from.y + to.y) / 2 };
  if (sameLayer && portrait) middle.y -= 90;
  else if (sameLayer) middle.x -= 90;
  return { start: cut(from, 1, 0), bend: middle, end: cut(to, -1, 6) };
}

function edgePath(from, to, portrait) {
  const { start, bend, end } = edgeCurve(from, to, portrait);
  return `M${start.x} ${start.y}Q${bend.x} ${bend.y} ${end.x} ${end.y}`;
}

function nearest(points, shown, current, [dx, dy]) {
  const origin = points.get(current);
  let best = null;
  for (const id of shown) {
    const point = points.get(id);
    const along = (point.x - origin.x) * dx + (point.y - origin.y) * dy;
    const aside = Math.abs((point.x - origin.x) * dy) + Math.abs((point.y - origin.y) * dx);
    if (id === current || along <= 1) continue;
    const cost = along + aside * 2;
    if (!best || cost < best.cost) best = { id, cost };
  }
  return best?.id ?? null;
}

function markers(graphId) {
  const defs = svg("defs");
  for (const kind of ["plain", "strong"]) {
    const marker = svg("marker", {
      id: `${graphId}-${kind}`,
      viewBox: "0 0 8 8",
      refX: 5,
      refY: 4,
      markerWidth: 8,
      markerHeight: 8,
      markerUnits: "userSpaceOnUse",
      orient: "auto",
    });
    marker.append(svg("path", { d: "M0 0L8 4L0 8z", class: `arrow-${kind}` }));
    defs.append(marker);
  }
  return defs;
}

const nodeShape = (node, { x, y }) =>
  node.kind === "address"
    ? svg("circle", { cx: x, cy: y, r: RADIUS, class: "node-shape" })
    : svg("rect", {
        x: x - 27,
        y: y - 15,
        width: 54,
        height: 30,
        rx: node.kind === "contract" ? 3 : 15,
        class: "node-shape",
      });

function nodeLabel(graph, node, { copy, ui, marks }) {
  const hidden = !isOpened(graph, ui.opened, node.id);
  const received = graph.edges
    .filter((edge) => edge.to === node.id)
    .map((edge) => formatAmount(graph, edge))
    .join(", ");
  return [
    copy.asset[node.kind],
    node.id,
    received && `${copy.received} ${received}`,
    hidden && copy.unopened,
    marks.has(node.id) && marks.get(node.id),
  ]
    .filter(Boolean)
    .join(" / ");
}

function drawNode(graph, node, layout, context) {
  const { ui, marks, portrait } = context;
  const point = layout.points.get(node.id);
  const group = svg("g", {
    id: `node-${graph.id}-${node.id}`,
    class: [
      "node",
      `is-${node.kind}`,
      ui.selected === node.id && "is-selected",
      marks.has(node.id) && "is-marked",
    ]
      .filter(Boolean)
      .join(" "),
    role: "button",
    tabindex: ui.cursor === node.id ? 0 : -1,
    "aria-pressed": ui.selected === node.id,
    "aria-label": nodeLabel(graph, node, context),
  });
  group.dataset.node = node.id;
  // 指で押しやすいように、見える丸より広い当たり判定を置く。
  group.append(
    svg("circle", {
      cx: point.x,
      cy: point.y,
      r: node.kind === "address" ? 24 : 32,
      class: "node-hit",
    }),
    nodeShape(node, point),
    svg("text", { x: point.x, y: point.y + 4, class: "node-id" }, node.id),
  );
  if (!isOpened(graph, ui.opened, node.id))
    group.append(
      svg("circle", { cx: point.x + 15, cy: point.y - 15, r: 8, class: "node-more" }),
      svg("text", { x: point.x + 15, y: point.y - 11, class: "node-plus" }, "+"),
    );
  const incoming = graph.edges.filter((edge) => edge.to === node.id && edge.asset === graph.unit);
  if (incoming.length === 1 && layout.laneStep >= 56) {
    // 下から来る線に重ならないように、そのときだけ額を上へ置く。
    const above = !portrait && layout.points.get(incoming[0].from).y > point.y;
    group.append(
      svg(
        "text",
        { x: point.x, y: point.y + (above ? -25 : 32), class: "node-amount" },
        formatAmount(graph, incoming[0]).split(" ")[0],
      ),
    );
  }
  return group;
}

function drawEdge(graph, edge, layout, { portrait, ui, marks }) {
  const largest = Math.max(
    ...graph.edges.filter((entry) => entry.asset === graph.unit).map((entry) => entry.amount),
  );
  const near = ui.selected === edge.from || ui.selected === edge.to;
  const onTrail = marks.has(edge.from) && marks.has(edge.to) && !graph.open;
  const strong = near || onTrail;
  return svg("path", {
    d: edgePath(layout.points.get(edge.from), layout.points.get(edge.to), portrait),
    class: ["edge", edge.asset !== graph.unit && "is-other", strong && "is-strong"]
      .filter(Boolean)
      .join(" "),
    "stroke-width":
      edge.asset === graph.unit ? (1.4 + 4 * Math.sqrt(edge.amount / largest)).toFixed(2) : 1.4,
    "marker-end": `url(#${graph.id}-${strong ? "strong" : "plain"})`,
  });
}

function drawing(graph, shown, context) {
  const layout = layoutGraph(graph, context.portrait);
  const root = svg("svg", {
    viewBox: `0 0 ${layout.width} ${layout.height}`,
    class: "graph",
    role: "group",
    "aria-label": graph.title[context.lang],
    "aria-describedby": `${graph.id}-help`,
  });
  root.append(
    markers(graph.id),
    ...graph.edges
      .filter((edge) => shown.has(edge.from) && isOpened(graph, context.ui.opened, edge.from))
      .map((edge) => drawEdge(graph, edge, layout, context)),
    ...graph.nodes
      .filter((node) => shown.has(node.id))
      .map((node) => drawNode(graph, node, layout, context)),
  );
  if (graph.start?.length === shown.size)
    root.append(
      svg(
        "text",
        { x: layout.width / 2, y: layout.height * 0.72, class: "graph-empty" },
        context.copy.graphEmpty,
      ),
    );
  root.addEventListener("click", (event) => {
    const id = event.target.closest(".node")?.dataset.node;
    if (id) context.onSelect(id);
  });
  root.addEventListener("keydown", (event) => {
    const id = event.target.closest(".node")?.dataset.node;
    if (!id) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      context.onSelect(id);
      return;
    }
    if (!ARROWS[event.key]) return;
    event.preventDefault();
    const target = nearest(layout.points, shown, id, ARROWS[event.key]);
    if (!target) return;
    context.ui.cursor = target;
    for (const node of root.querySelectorAll(".node"))
      node.setAttribute("tabindex", node.dataset.node === target ? 0 : -1);
    root.querySelector(`[data-node="${target}"]`).focus();
  });
  return root;
}

function transferList(graph, edges, key, context, emptyText) {
  if (edges.length === 0) return element("p", emptyText, "quiet");
  const list = element("ul", undefined, "transfers");
  for (const edge of edges) {
    const item = element("li");
    item.append(
      button(edge[key], () => context.onSelect(edge[key]), "node-link"),
      element("span", formatAmount(graph, edge), "transfer-amount"),
      element("span", `${edge.time} · ${edge.tx}`, "quiet"),
    );
    list.append(item);
  }
  return list;
}

function detail(graph, context) {
  const { copy, lang, ui } = context;
  const panel = box("node-detail");
  panel.id = `${graph.id}-detail`;
  const node = graph.nodes.find((entry) => entry.id === ui.selected);
  if (!node) {
    panel.append(element("p", copy.graphPick, "quiet"));
    return panel;
  }
  const heading = box("node-heading", element("h4", node.id), element("code", node.address));
  const facts = element("dl", undefined, "facts");
  for (const fact of node.facts)
    facts.append(box("", element("dt", fact.label[lang]), element("dd", fact.value[lang])));
  const byTime = (left, right) => left.time.localeCompare(right.time);
  const received = graph.edges.filter((edge) => edge.to === node.id).sort(byTime);
  panel.append(
    heading,
    ...context.actions(node.id),
    facts,
    box(
      "transfer-columns",
      box(
        "",
        element("h5", copy.received),
        transferList(graph, received, "from", context, copy.nothingReceived),
      ),
      box(
        "",
        element("h5", copy.sent),
        transferList(graph, outgoing(graph, node.id).sort(byTime), "to", context, copy.nothingSent),
      ),
    ),
  );
  return panel;
}

/**
 * marks は回答に入れたアドレス (id → 読み上げ用の説明)、actions は選んだアドレスに
 * 対して回答欄が出すボタン。グラフ自身は、何が正解かを知らない。
 */
export function graphView(graph, context) {
  const { copy, lang, ui } = context;
  const shown = revealedNodes(graph, ui.opened);
  if (!shown.has(ui.cursor)) ui.cursor = [...shown][0];
  const help = element("p", copy.graphHelp, "quiet graph-help");
  help.id = `${graph.id}-help`;
  const visible = graph.edges.filter(
    (edge) => shown.has(edge.from) && isOpened(graph, ui.opened, edge.from),
  );
  const table = element("details", undefined, "graph-table");
  table.open = ui.tableOpen;
  table.addEventListener("toggle", () => {
    ui.tableOpen = table.open;
  });
  table.append(
    element("summary", copy.graphList),
    dataTable(
      [copy.transaction, copy.time, copy.from, copy.to, copy.amount],
      [...visible]
        .sort((left, right) => left.time.localeCompare(right.time))
        .map((edge) => ({
          cells: [edge.tx, edge.time, edge.from, edge.to, formatAmount(graph, edge)],
        })),
      graph.title[lang],
    ),
  );
  return box("graph-view", drawing(graph, shown, context), detail(graph, context), help, table);
}
