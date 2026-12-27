// Every team pins addresses on one board, and all of them see it.
module.exports.default = {
  initialState: ({ teamIds }) => ({ board: Object.fromEntries(teamIds.map((id) => [id, {}])) }),
  validateOp: (_state, _team, { kind, url }) =>
    kind === "register" && url.startsWith("https://")
      ? { ok: true }
      : { ok: false, error: "must_be_https" },
  applyOp: ({ board }, team, { service, url }) => ({
    board: { ...board, [team]: { ...board[team], [service]: url } },
  }),
  projectForTeam: ({ board }) => ({ board }),
};
