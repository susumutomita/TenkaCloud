export function edgesFor(s) {
  const playing = s.phase === "running",
    blocked = s.mode !== "open" || s.appPolicy === "restricted",
    online = s.mode !== "offline";
  const ingress = blocked ? "blocked" : "attack";
  let settings = "normal";
  if (!online) settings = "off";
  else if (s.mode === "verified") settings = "blocked";
  else if (playing && s.target === 70) settings = "attack";
  return {
    ingress: playing ? ingress : "idle",
    settings,
    telemetry: online ? "normal" : "off",
  };
}
