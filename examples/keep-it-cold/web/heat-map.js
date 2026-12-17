// Decorative city origins and all activity are fictional exercise traffic.
export const routes = [
  { id: "west", origin: "北米西部", path: "M124 233 Q440 9 699 188" },
  { id: "east", origin: "北米東部", path: "M244 211 Q461 45 699 188" },
  { id: "europe", origin: "欧州", path: "M438 170 Q590 85 699 188" },
  { id: "south", origin: "南米", path: "M280 371 Q528 363 699 188" },
  { id: "asia", origin: "東南アジア", path: "M641 292 Q670 236 699 188" },
  ...[
    ["canada", 171, 181, 405, 34],
    ["pacific", 107, 256, 383, 99],
    ["central", 232, 267, 473, 135],
    ["andean", 264, 323, 466, 362],
    ["southeast", 301, 398, 531, 416],
    ["uk", 421, 155, 567, 44],
    ["north", 479, 130, 597, 52],
    ["med", 470, 191, 588, 118],
    ["africa-north", 471, 237, 618, 296],
    ["africa-south", 495, 310, 623, 381],
    ["middle", 531, 221, 629, 255],
    ["south-asia", 585, 240, 648, 260],
    ["central-asia", 568, 151, 642, 89],
    ["north-asia", 626, 110, 701, 62],
    ["oceania", 775, 367, 894, 212],
    ["nz", 828, 380, 930, 258],
  ].map(([id, x, y, qx, qy]) => ({
    id,
    origin: "模擬発信元",
    path: `M${x} ${y} Q${qx} ${qy} 699 188`,
  })),
];
export function mapFlow(s) {
  const active = s.phase === "running",
    disconnected = s.mode === "offline",
    local = s.mode === "verified";
  const app = s.appPolicy !== "restricted",
    ops = s.twoRounds ? !s.exposedKeyDisabled : s.opsPolicy !== "scoped";
  let outbound = "normal";
  if (disconnected) outbound = "off";
  else if (local) outbound = "blocked";
  else if (active && s.target === 70) outbound = "threat";
  const inbound = app || ops ? "threat" : "blocked";
  const telemetry = s.awaitingSample ? "quiet" : "normal";
  return {
    inbound: active ? inbound : "quiet",
    outbound,
    telemetry: disconnected ? "off" : telemetry,
  };
}
// Low-detail original map sketch. Not a boundary or location dataset.
const coast =
  "M38 170l20 -37 26 -13 39 -14 30 -20 38 6 13 14 35 -15 34 12 4 20 -14 14 -27 -6 -15 17 -11 15 13 11 26 1 22 24 -27 10 -38 -4 -21 16 -27 8 -14 25 13 13 18 9 3 17 -27 -11 -22 -21 -18 -23 -30 -13 -23 -28 -9 -34z M178 116l15 -20 20 3 10 13 -15 8z M260 268l31 6 26 23 21 7 13 26 -19 25 -12 30 -24 29 -8 17 -17 -6 -3 -43 -14 -31 -7 -27 -13 -20 10 -23z M326 81l34 -18 30 3 5 21 -18 26 -38 7 -10 -11z M406 153l11 -14 12 4 2 15 -7 12 -11 1z M428 182l17 -22 20 -6 6 -18 22 -15 34 0 26 -13 35 -6 22 12 31 -9 33 18 37 -8 31 18 39 -2 17 17 -10 15 -29 4 -19 24 -26 4 -11 22 -24 7 -22 27 -19 -1 -12 -17 -23 -8 -13 33 -17 -15 -9 -27 -32 -1 -18 5 -20 -18 -17 4 -28 -15 -25 6 -9 -5z M446 214l30 -9 22 9 15 20 24 13 2 31 -18 31 -14 11 -15 34 -14 6 -13 -26 -14 -27 -1 -27 -24 -10 -11 -25 16 -21z M517 218l22 4 20 15 -9 15 -12 -5z M641 267l17 12 13 26 -4 5 -15 -15z M679 303l23 7 4 9 -32 -3z M711 296l24 9 15 5 -7 9 -25 -4z M701 198l10 -14 12 -10 2 8 -11 16 -7 15 -8 3z M733 332l27 -12 20 9 22 -2 17 27 -2 28 -24 6 -25 -14 -23 8 -16 -17z M819 390l10 -18 7 2 -3 20 -12 12 -5 -4z M531 336l7 -14 5 -1 4 11 -10 22 -7 4z";
const svgNS = "http://www.w3.org/2000/svg";
const suspiciousOrder = ["asia", "europe", "east", "south-asia", "west", "africa-north", "canada"];
export function inboundFlow(s, id, index) {
  if (s.phase !== "running") return "quiet";
  const normal = index % 2 === 0 ? "background" : "quiet";
  if (s.appPolicy !== "legacy") return normal; // The second incident starts within the cloud, not a new worldwide burst.
  const number =
    [
      { before: 6, count: 1 },
      { before: 14, count: 2 },
      { before: 24, count: 4 },
    ].find((x) => s.t < x.before)?.count ?? 7;
  return suspiciousOrder.indexOf(id) >= 0 && suspiciousOrder.indexOf(id) < number
    ? "threat"
    : normal;
}
export function mountHeatMap(svg) {
  const node = (name, attrs = {}, parent = svg) => {
    const n = document.createElementNS(svgNS, name);
    for (const [key, value] of Object.entries(attrs)) n.setAttribute(key, value);
    parent.append(n);
    return n;
  };
  const defs = node("defs");
  const dots = node(
    "pattern",
    { id: "land-pattern", width: 6, height: 6, patternUnits: "userSpaceOnUse" },
    defs,
  );
  node("circle", { cx: 2, cy: 2, r: 0.9, fill: "#4a829e", opacity: 0.77 }, dots);
  const grid = node(
    "pattern",
    { id: "ocean-grid", width: 40, height: 40, patternUnits: "userSpaceOnUse" },
    defs,
  );
  node("path", { d: "M40 0H0V40", fill: "none", stroke: "#1e3d56", "stroke-width": 0.7 }, grid);
  node("rect", { width: 960, height: 480, fill: "url(#ocean-grid)", opacity: 0.74 });
  node("path", { d: coast, fill: "#122d42", stroke: "#38627c", "stroke-width": 0.6 });
  node("path", { d: coast, fill: "url(#land-pattern)" });
  for (const [x, y, label] of [
    [118, 158, "NORTH AMERICA"],
    [264, 352, "SOUTH AMERICA"],
    [436, 130, "EUROPE"],
    [476, 275, "AFRICA"],
    [585, 149, "ASIA"],
    [741, 401, "OCEANIA"],
  ]) {
    node("text", { x, y, class: "geolabel" }).textContent = label;
  }
  const channels = [];
  for (const [i, r] of routes.entries())
    channels.push({ ...makePath(r.path, "inbound", i), id: r.id, i });
  channels.push(makePath("M699 188 Q750 173 773 241 T844 313", "outbound", 0));
  channels.push(makePath("M844 313 Q800 310 768 255 T699 188", "telemetry", 1));
  for (const { path } of routes) {
    const [x, y] = path.match(/^M(\d+) (\d+)/).slice(1);
    node("circle", { cx: x, cy: y, r: 3, class: "origin-dot" });
  }
  function makePath(d, type, i) {
    const g = node("g", { class: "map-channel", "data-channel": type });
    node("path", { d, class: "channel-glow" }, g);
    node("path", { d, class: "channel-line" }, g);
    const speed = type === "inbound" ? 0.9 + ((i * 7) % 11) / 10 : 1.65;
    for (let j = 0; j < (type === "inbound" ? 2 : 1); j++) {
      const pulse = node(
        "circle",
        { r: type === "inbound" ? 2.2 + (i % 3) * 0.35 : 4.3, class: "packet-light" },
        g,
      );
      node(
        "animateMotion",
        {
          path: d,
          dur: `${speed}s`,
          begin: `${-(i * 0.137 + (j * speed) / 2)}s`,
          repeatCount: "indefinite",
        },
        pulse,
      );
    }
    return { g, type };
  }
  return (s) => {
    const show = mapFlow(s);
    for (const { g, type, id, i } of channels)
      g.dataset.flow = type === "inbound" ? inboundFlow(s, id, i) : show[type];
  };
}
