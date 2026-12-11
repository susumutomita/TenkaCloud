const KNOWN_ACTORS = Object.freeze({
  you: "あなたが冷蔵庫で戻した",
  cloud: "クラウドから戻した",
});
const UNKNOWN_ACTOR = "誰かが変えた（ログで調べよう）";

export function setpointRows(setpoints, clockOf) {
  return setpoints.map((entry) => {
    const known = Object.hasOwn(KNOWN_ACTORS, entry.by);
    return {
      time: clockOf(entry.t),
      actor: known ? KNOWN_ACTORS[entry.by] : UNKNOWN_ACTOR,
      from: `${entry.from}℃`,
      to: `${entry.to}℃`,
      unsafe: !known,
    };
  });
}
