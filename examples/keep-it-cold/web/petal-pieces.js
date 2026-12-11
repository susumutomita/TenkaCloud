export const PETAL_COUNT = 90;
export const PETAL_COLORS = Object.freeze(["#ffc1d6", "#ff9ec2", "#ffe3ee", "#ffd166", "#ffffff"]);
const FALL_MIN_S = 3.2;
const FALL_SPREAD_S = 2.6;
const DELAY_SPREAD_S = 1.6;
const DRIFT_SPREAD_VW = 24;

const round2 = (value) => Math.round(value * 100) / 100;

// `random` is injected so the layout is reproducible in tests.
export function petalPieces(random, count = PETAL_COUNT) {
  return Array.from({ length: count }, () => ({
    leftPercent: round2(random() * 100),
    delayS: round2(random() * DELAY_SPREAD_S),
    fallS: round2(FALL_MIN_S + random() * FALL_SPREAD_S),
    driftVw: round2((random() - 0.5) * DRIFT_SPREAD_VW),
    spinDeg: Math.round(random() * 720 - 360),
    sizePx: Math.round(8 + random() * 8),
    color: PETAL_COLORS[Math.floor(random() * PETAL_COLORS.length) % PETAL_COLORS.length],
  }));
}
