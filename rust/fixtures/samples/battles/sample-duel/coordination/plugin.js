// Once every team is ready, there is a new coin each second. Each team may take each coin once.
const { createHash } = require("node:crypto");

const SECOND = 1000;
const MOST = 200;
const name = (secret, index) =>
  createHash("sha256").update(`${secret} ${index}`).digest("hex").slice(0, 12);

module.exports.default = {
  tickOnRequest: true,
  initialState: ({ teamIds, matchSecret }) => ({
    secret: matchSecret,
    now: 0,
    began: null,
    ready: [],
    taken: Object.fromEntries(teamIds.map((id) => [id, []])),
  }),
  tick: (state, now) => ({ ...state, now }),
  validateOp(state, team, { kind, coin }) {
    if (kind === "ready")
      return state.ready.includes(team) ? { ok: false, error: "already_ready" } : { ok: true };
    if (kind !== "take") return { ok: false, error: "unknown_move" };
    if (!coins(state).includes(coin)) return { ok: false, error: "no_such_coin" };
    return state.taken[team].includes(coin) ? { ok: false, error: "already_taken" } : { ok: true };
  },
  applyOp(state, team, { kind, coin }) {
    if (kind === "take")
      return { ...state, taken: { ...state.taken, [team]: [...state.taken[team], coin] } };
    const ready = [...state.ready, team];
    const all = ready.length === Object.keys(state.taken).length;
    return { ...state, ready, began: all ? state.now : null };
  },
  projectForTeam: (state, team) => ({
    phase: state.began === null ? "waiting" : "playing",
    points: 10 * state.taken[team].length,
    coins: coins(state).map((id) => ({ id, mine: state.taken[team].includes(id) })),
  }),
  teamScores: ({ taken }) =>
    Object.fromEntries(Object.entries(taken).map(([team, coins]) => [team, 10 * coins.length])),
};

function coins({ secret, now, began }) {
  if (began === null) return [];
  const count = Math.min(MOST, 1 + Math.floor((now - began) / SECOND));
  return Array.from({ length: count }, (_, index) => name(secret, index));
}
