import { kitchenHud } from "./kitchen.js";

const STEEL = ["#627486", "#96a5ad", "#566575", "#67788a", "#d7e1e6", "#475666"];
const DARK = ["#202e3f", "#344659", "#172334", "#1b283c", "#495968", "#111d2a"];
const BLUE = ["#14283b", "#264758", "#142438", "#182e42", "#285067", "#0e1a29"];
const box = (x, y, z, w, h, d, paint, kind = "") => ({ x, y, z, w, h, d, paint, kind });
const model = [
  box(0, 1.14, 0, 1.68, 2.22, 1.15, STEEL, "metal"),
  box(0, 0.15, 0.595, 1.64, 0.18, 0.07, DARK, "vent"),
  box(0, 1.68, 0.612, 1.64, 1.1, 0.13, STEEL, "upper"),
  box(0, 0.725, 0.612, 1.64, 0.77, 0.13, STEEL, "lower"),
  box(-0.645, 1.67, 0.72, 0.068, 0.57, 0.11, DARK),
  box(-0.645, 0.75, 0.72, 0.068, 0.41, 0.11, DARK),
  box(-0.645, 1.67, 0.782, 0.068, 0.48, 0.031, STEEL),
  box(-0.645, 0.75, 0.782, 0.068, 0.34, 0.031, STEEL),
  box(0.43, 1.94, 0.689, 0.46, 0.205, 0.032, DARK, "display"),
  box(-0.6, 0.035, -0.36, 0.18, 0.1, 0.2, DARK),
  box(0.6, 0.035, -0.36, 0.18, 0.1, 0.2, DARK),
  box(-0.6, 0.035, 0.39, 0.18, 0.1, 0.2, DARK),
  box(0.6, 0.035, 0.39, 0.18, 0.1, 0.2, DARK),
  box(0, -0.055, 0, 2.26, 0.12, 1.88, BLUE),
  box(0, -0.128, 0, 2.39, 0.042, 2.01, [
    "#245b78",
    "#4be0ef",
    "#24617b",
    "#235069",
    "#3b94b7",
    "#101d31",
  ]),
  box(0, -0.197, 0, 2.48, 0.095, 2.1, DARK),
];
const faces = [
  [0, 1, 2, 3],
  [5, 4, 7, 6],
  [4, 0, 3, 7],
  [1, 5, 6, 2],
  [3, 2, 6, 7],
  [4, 5, 1, 0],
];
const normals = [
  [0, 0, 1],
  [0, 0, -1],
  [-1, 0, 0],
  [1, 0, 0],
  [0, 1, 0],
  [0, -1, 0],
];
const mix = (a, b, t) => a + (b - a) * t;
const vec = (a, b, t) => a.map((v, i) => mix(v, b[i], t));
const TAU = Math.PI * 2,
  ANIM = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
export function packetOutcome(mode, kind) {
  if (mode === "offline") return "blocked";
  return kind === "attack" && mode === "verified" ? "blocked" : kind;
}
export function packetColor(outcome) {
  return { attack: "#ff6273", blocked: "#ffd166", normal: "#58edff" }[outcome];
}
export function mountWorld(world, streams, getState, { compact = false } = {}) {
  const ctx = world.getContext("2d"),
    fx = streams.getContext("2d");
  if (!ctx || !fx) return;
  let w,
    h,
    small,
    scale,
    center,
    sy,
    last = 0,
    elapsed = 0,
    dirty = true,
    modelKey = "",
    hudState,
    hudCache = null;
  const routes = [
    { origin: [-4.35, 0.42, -1.6], kind: "attack", lane: 0 },
    { origin: [3.9, 0.6, -1.65], kind: "attack", lane: 1 },
    { origin: [-3.95, 0.22, 2.05], kind: "attack", lane: 2 },
    { origin: [3.3, 0.19, 2.45], kind: "normal", lane: 3 },
    { origin: [0.25, 0.35, -4], kind: "normal", lane: 4 },
  ];
  function dimensions() {
    const { width, height } = world.getBoundingClientRect();
    if (!width || !height) return;
    const dpi = Math.min(devicePixelRatio || 1, 2);
    for (const c of [world, streams]) {
      c.width = Math.round(width * dpi);
      c.height = Math.round(height * dpi);
    }
    for (const c of [ctx, fx]) c.setTransform(dpi, 0, 0, dpi, 0, 0);
    w = width;
    h = height;
    small = w <= 650;
    scale = small ? Math.min(w * 0.254, 108) : Math.min(h * 0.205, w * 0.122, 165);
    center = w * 0.51;
    sy = small ? 355 : h * 0.73;
    if (compact) {
      scale = Math.min(h * 0.315, w * 0.295);
      sy = h * 0.82;
    }
    dirty = true;
  }
  new ResizeObserver(dimensions).observe(world);
  dimensions();
  const yaw = -0.56,
    pitch = 0.3;
  const ca = Math.cos(yaw),
    sa = Math.sin(yaw),
    cp = Math.cos(pitch),
    sp = Math.sin(pitch);
  function project([x, y, z]) {
    const k = x * sa + z * ca,
      rx = x * ca - z * sa,
      ry = y * cp - k * sp,
      depth = y * sp + k * cp;
    const perspective = 1 / Math.max(0.65, 1 - depth * 0.042);
    return [center + rx * scale * perspective, sy - ry * scale * perspective, depth];
  }
  function poly(c, ps, fill, stroke, line = 1) {
    c.beginPath();
    ps.forEach(([x, y], i) => {
      if (i) c.lineTo(x, y);
      else c.moveTo(x, y);
    });
    c.closePath();
    if (fill) {
      c.fillStyle = fill;
      c.fill();
    }
    if (stroke) {
      c.strokeStyle = stroke;
      c.lineWidth = line;
      c.stroke();
    }
  }
  function line(c, ps, color, width = 1) {
    c.beginPath();
    ps.forEach(([x, y], i) => {
      if (i) c.lineTo(x, y);
      else c.moveTo(x, y);
    });
    c.strokeStyle = color;
    c.lineWidth = width;
    c.stroke();
  }
  function circle(c, x, y, r, fill, stroke) {
    c.beginPath();
    c.arc(x, y, r, 0, TAU);
    if (fill) {
      c.fillStyle = fill;
      c.fill();
    }
    if (stroke) {
      c.strokeStyle = stroke;
      c.lineWidth = 1;
      c.stroke();
    }
  }
  const screenPoint = ([x, y, z]) => project([x, y, z]);
  function path(route, t) {
    const end = [0.96, 0.2, 0.02];
    const point = vec(route.origin, end, t);
    point[1] += (route.lane === 3 ? 0.38 : 0.6 + route.lane * 0.12) * Math.sin(t * Math.PI);
    point[2] += 0.3 * Math.sin(t * Math.PI) * (route.lane % 2 === 0 ? 1 : -1);
    return project(point);
  }
  const fridgeWindow = {
    upper: { bottom: 1.17, top: 1.78, shelves: [{ id: "ice", y: 1.42 }] },
    lower: {
      bottom: 0.37,
      top: 1.07,
      shelves: [
        { id: "tuna", y: 0.94 },
        { id: "choc", y: 0.73 },
        { id: "gratin", y: 0.52 },
      ],
    },
  };
  function drawFoodSlot({ id, status, x, py, font, icon }) {
    if (status === "waste") {
      if (id === "ice" || id === "choc")
        line(
          ctx,
          [
            [x - font * 0.43, py + font * 0.07],
            [x - font * 0.22, py + font * 0.14],
            [x + font * 0.4, py + font * 0.1],
          ],
          id === "ice" ? "#ffd6c8" : "#ce9869",
          Math.max(2, font * 0.13),
        );
      ctx.globalAlpha = 0.33;
      ctx.font = font + "px system-ui";
      ctx.fillText(icon, x, py);
      ctx.globalAlpha = 1;
      ctx.fillStyle = "#ffdfd0";
      ctx.font = "900 " + font + "px system-ui";
      ctx.fillText("×", x, py + 1);
    } else if (status === "served") {
      ctx.fillStyle = "#b4f5db";
      ctx.font = "800 " + font + "px system-ui";
      ctx.fillText("✓", x, py);
    } else {
      ctx.font = font + "px system-ui";
      ctx.fillText(icon, x, py);
    }
  }
  function drawHeat(top, z, motion) {
    for (const [i, x] of [-0.37, 0.02, 0.43].entries()) {
      const ys = Array.from({ length: 13 }, (_, j) => {
        const y = top + 0.035 + j * 0.019;
        return project([x + Math.sin(j * 0.66 - motion + i) * 0.062, y, z + 0.013]);
      });
      line(ctx, ys, "#ffc39a", Math.max(1.1, scale * 0.027));
    }
  }
  function drawShelves(shelves, hud, z, hot) {
    for (const { id, y } of shelves) {
      const row = hud.rows.find((x) => x.id === id),
        font = Math.max(13, scale * 0.26),
        xs = [-0.27, 0.11, 0.49];
      if (!row) continue;
      line(
        ctx,
        [
          [-0.47, y - 0.13, z],
          [0.7, y - 0.13, z],
        ].map(project),
        hot ? "#e88c6799" : "#9bddf199",
        1.4,
      );
      ctx.textAlign = "center";
      for (const [i, status] of row.slots.entries()) {
        const [x, py] = project([xs[i], y, z + 0.008]);
        drawFoodSlot({ id, status, x, py, font, icon: row.icon });
      }
      ctx.textAlign = "start";
    }
  }
  function drawWindow(kind, s, hud, motion) {
    const { bottom, top, shelves } = fridgeWindow[kind],
      z = 0.678;
    const hot = kind === "upper" ? s.freezer > -12 : s.temp > 8;
    const chamber = hot ? "#78352c" : "#133c50",
      edge = hot ? "#ffa27c" : "#7dcfe3";
    const frame = (l, r, b, t) =>
      [
        [l, b, z],
        [r, b, z],
        [r, t, z],
        [l, t, z],
      ].map(project);
    poly(ctx, frame(-0.49, 0.72, bottom, top), chamber, "#0a1824", Math.max(2, scale * 0.043));
    poly(ctx, frame(-0.49, 0.72, bottom, top), null, edge, 1);
    drawShelves(shelves, hud, z, hot);
    if (hot) drawHeat(top, z, motion);
  }
  function sortedFaces() {
    const queue = [];
    for (const m of model) {
      const vx = m.w / 2,
        vy = m.h / 2,
        vz = m.d / 2;
      const ps = [
        [-vx, -vy, vz],
        [vx, -vy, vz],
        [vx, vy, vz],
        [-vx, vy, vz],
        [-vx, -vy, -vz],
        [vx, -vy, -vz],
        [vx, vy, -vz],
        [-vx, vy, -vz],
      ].map(([x, y, z]) => screenPoint([x + m.x, y + m.y, z + m.z]));
      faces.forEach((f, i) => {
        const [nx, ny, nz] = normals[i];
        if (nx * sa * cp + ny * sp + nz * ca * cp <= 0) return;
        const quad = f.map((j) => ps[j]);
        queue.push({ q: quad, i, m, d: quad.reduce((a, v) => a + v[2], 0) / 4 });
      });
    }
    queue.sort((a, b) => a.d - b.d);
    return queue;
  }
  function paintFace(q, i, m) {
    const brushed = ["metal", "upper", "lower"].includes(m.kind) && (i === 0 || i === 2);
    if (brushed) paintBrushedFace(q, i);
    else poly(ctx, q, m.paint[i], "#203040", 0.75);
  }
  function paintBrushedFace(q, i) {
    const [a, b, c, d] = q;
    const g = ctx.createLinearGradient(d[0], d[1], b[0], b[1]);
    for (const [p, c] of i === 0
      ? [
          [0, "#b7c5cf"],
          [0.24, "#6e8190"],
          [0.49, "#b5c7d2"],
          [0.75, "#8698a5"],
          [1, "#4c6171"],
        ]
      : [
          [0, "#678191"],
          [0.55, "#324959"],
          [1, "#1d2a39"],
        ])
      g.addColorStop(p, c);
    poly(ctx, q, g, "#182736", 1);
    for (let row = 1; row < 42; row++) {
      const v = row / 43;
      line(ctx, [vec(a, d, v), vec(b, c, v)], row % 3 === 0 ? "#ffffff17" : "#14253512", 0.5);
    }
    line(ctx, [d, c, b], "#d4e6ee56", 0.7);
  }
  function drawSurface({ q, i, m }, s, hud) {
    paintFace(q, i, m);
    if (i === 0 && m.kind === "upper") {
      const p = project([-0.4, 2.02, 0.686]);
      ctx.fillStyle = "#26394b";
      ctx.font = "700 " + Math.max(6, scale * 0.054) + "px system-ui";
      ctx.fillText("TENKA", p[0], p[1]);
    }
    if (i === 0 && m.kind === "display" && !hud) {
      const p = project([0.255, 1.905, 0.708]);
      ctx.fillStyle = s.target > 4 ? "#ff687b" : "#79f7ff";
      ctx.font = "700 " + Math.max(9, scale * 0.092) + "px monospace";
      ctx.fillText(s.target + "°C", p[0], p[1]);
    }
    if (i === 0 && m.kind === "vent") {
      const [a, b, c, d] = q;
      for (let j = 1; j < 13; j++)
        line(ctx, [vec(a, b, j / 13), vec(d, c, j / 13)], "#73839977", 0.75);
    }
  }
  function drawShadowAndOrigins() {
    const shadow = ctx.createRadialGradient(
      center,
      sy + scale * 0.06,
      0,
      center,
      sy + scale * 0.06,
      scale * 1.38,
    );
    shadow.addColorStop(0, "#01050bdc");
    shadow.addColorStop(1, "#01050b00");
    ctx.fillStyle = shadow;
    ctx.fillRect(center - scale * 1.5, sy - scale * 1.4, scale * 3, scale * 3);
    for (const r of compact ? [] : routes) {
      const [x, y] = project(r.origin);
      circle(ctx, x, y, 8, "#101c31", "#4671a899");
      circle(ctx, x, y, 2.4, r.kind === "attack" ? "#ff7884" : "#68ebfc");
      line(
        ctx,
        Array.from({ length: 35 }, (_, i) => path(r, i / 34)),
        "#5276a477",
      );
    }
  }
  function drawFloor() {
    for (let i = -11; i <= 11; i++) {
      const color = i % 4 === 0 ? "#3c68924a" : "#29537c37";
      line(ctx, [project([i, -0.26, -11]), project([i, -0.26, 11])], color);
      line(ctx, [project([-11, -0.26, i]), project([11, -0.26, i])], color);
    }
    for (const [i, r] of [1.65, 2.3, 3.1, 4.15].entries()) {
      const inner = i === 0;
      const points = Array.from({ length: 81 }, (_, step) => {
        const a = (TAU * step) / 80;
        return project([r * Math.cos(a), -0.248, r * Math.sin(a)]);
      });
      line(ctx, points, inner ? "#63deff74" : "#529cec36", inner ? 1.4 : 1);
    }
  }
  function drawFridgeContents(s, hud, motion) {
    // Draw front apertures after the shell so face-sort can't cover the lower shelf.
    drawWindow("upper", s, hud, motion);
    drawWindow("lower", s, hud, motion);
    const p = project([0.65, 1.966, 0.716]);
    ctx.textAlign = "right";
    ctx.font = "750 " + Math.max(9, scale * 0.115) + "px monospace";
    ctx.fillStyle = s.target > 4 ? "#ff9b83" : "#9decf9";
    ctx.fillText(s.target + "°C", p[0], p[1]);
    ctx.textAlign = "start";
  }
  function backdrop(s, hud, motion) {
    ctx.clearRect(0, 0, w, h);
    const y2 = small ? 330 : sy;
    const glow = ctx.createRadialGradient(
      center,
      y2,
      0,
      center,
      y2,
      small ? 184 : Math.min(510, w * 0.46),
    );
    glow.addColorStop(0, "#1b416b55");
    glow.addColorStop(0.46, "#17345b55");
    glow.addColorStop(1, "#11204100");
    ctx.fillStyle = glow;
    ctx.fillRect(0, 0, w, h);
    drawFloor();
    drawShadowAndOrigins();
    for (const face of sortedFaces()) drawSurface(face, s, hud);
    if (hud) drawFridgeContents(s, hud, motion);
  }
  function drawPacket(r, t, color) {
    const a = path(r, Math.max(0, t - 0.088)),
      b = path(r, t);
    fx.shadowColor = color;
    fx.shadowBlur = 11;
    line(fx, [a, b], color, 2.3);
    const ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
    fx.save();
    fx.translate(b[0], b[1]);
    fx.rotate(ang);
    fx.fillStyle = color;
    fx.fillRect(-3.5, -2, 7, 4);
    fx.restore();
    fx.shadowBlur = 0;
  }
  function drawBlock(r, cut, color) {
    const [x, y] = path(r, cut);
    const z = 6 + (ANIM ? 0 : 2 * Math.sin(elapsed * 5 + r.lane));
    circle(fx, x, y, z, color + "22", color);
    line(
      fx,
      [
        [x - 3, y],
        [x + 3, y],
      ],
      color,
      1.3,
    );
  }
  function drawPackets(r, cut, color) {
    for (let i = 0; i < 2; i++) {
      const speed = r.kind === "attack" ? 0.64 : 0.37;
      const t = ANIM ? (i + 0.6) * 0.27 : ((elapsed * speed + r.lane * 0.369 + i * 0.46) % 1) * cut;
      drawPacket(r, t, color);
    }
  }
  function drawRoute(r, s) {
    if (r.kind === "attack" && s.phase === "idle") return;
    const outcome = packetOutcome(s.mode, r.kind);
    const color = packetColor(outcome);
    const cut = outcome === "blocked" ? 0.71 : 1;
    const active = s.phase === "running" || (s.phase === "idle" && r.kind === "normal");
    line(
      fx,
      Array.from({ length: 21 }, (_, i) => path(r, (cut * i) / 20)),
      color + "5e",
      1.3,
    );
    if (outcome === "blocked") drawBlock(r, cut, color);
    if (!active) return;
    drawPackets(r, cut, color);
  }
  function drawGateway(s) {
    const gateway = project([0.96, 0.2, 0.02]);
    const pulse = ANIM ? 0 : 1.5 * Math.sin(elapsed * 5);
    const onlineColor = s.phase === "running" && s.mode === "open" ? "#ff6273" : "#58edff";
    const gatewayColor = s.mode === "offline" ? "#ffd166" : onlineColor;
    circle(fx, gateway[0], gateway[1], 9 + pulse, gatewayColor + "2b", gatewayColor);
    circle(fx, gateway[0], gateway[1], 2.2, gatewayColor);
  }
  function refreshHud(s) {
    if (s !== hudState) {
      hudState = s;
      hudCache = compact && s.food ? kitchenHud(s) : null;
    }
  }
  function drawModel(s, ts) {
    refreshHud(s);
    const hud = hudCache;
    const interiorHot = hud && (s.temp > 8 || s.freezer > -12);
    const motion = interiorHot && !ANIM ? Math.floor(ts / 95) * 0.45 : 0;
    const key = hud
      ? JSON.stringify([
          s.target,
          s.temp > 8,
          s.freezer > -12,
          hud.rows.map((r) => r.slots),
          motion,
        ])
      : String(s.target);
    if (dirty || key !== modelKey) {
      backdrop(s, hud, motion);
      dirty = false;
      modelKey = key;
    }
  }
  function tick(ts) {
    requestAnimationFrame(tick);
    if (!w || ts - last < 29) return;
    const dt = last ? Math.min(0.085, (ts - last) / 1000) : 0;
    last = ts;
    const s = getState();
    drawModel(s, ts);
    if (compact) return;
    fx.clearRect(0, 0, w, h);
    if (!ANIM) elapsed += dt;
    drawGateway(s);
    for (const r of routes) drawRoute(r, s);
  }
  requestAnimationFrame(tick);
}
