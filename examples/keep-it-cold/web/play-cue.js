export function nextSurface(s, lab) {
  if (s.phase !== "running" || s.verified) return null;
  if (!s.localReset) return "terminal";
  const second = s.checkpoints.some((x) => x.stage === "automation");
  if (second) {
    if (!lab.ops) return "terminal";
    if (s.opsPolicy !== "scoped" || !s.bucketPrivate || s.lambdaDrift) return "cloud";
    return s.target === 4 ? "cloud" : "terminal";
  }
  if (s.appPolicy === "legacy") return "terminal";
  return s.target === 4 ? null : "terminal";
}
