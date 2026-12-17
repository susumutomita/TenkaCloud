const KNOWN_ACTORS = Object.freeze({
  you: "あなたが冷蔵庫で戻した",
  cloud: "クラウドから戻した",
});
const UNKNOWN_ACTOR = "誰かが変えた（ログで調べよう）";

export function setpointRows(setpoints, clockOf, language = "ja") {
  const actors =
    language === "en"
      ? { you: "You reset it at the fridge", cloud: "Reset through AWS" }
      : KNOWN_ACTORS;
  const unknown = language === "en" ? "Unknown change. Check the logs." : UNKNOWN_ACTOR;
  return setpoints.map((entry) => {
    const known = Object.hasOwn(KNOWN_ACTORS, entry.by);
    return {
      time: clockOf(entry.t),
      actor: known ? actors[entry.by] : unknown,
      from: `${entry.from}℃`,
      to: `${entry.to}℃`,
      unsafe: !known,
    };
  });
}
