// Readbacks are supplied by the local Simulator. This is not a leaderboard or an
// authorization boundary: a browser participant controls their own game instance.
export function practiceProgress(evidence) {
  const s = evidence ?? {};
  const revision = s.deployedRevision;
  const app =
    typeof revision === "string" &&
    /^[A-Za-z0-9_-]{1,128}$/.test(revision) &&
    s.handler?.revision === revision &&
    s.handler?.telemetryForwarded === true;
  const storage = s.storage?.publicAccessBlocked === true;
  const permissions = s.permissions?.emergencyGrantActive === false;
  const service =
    app &&
    storage &&
    permissions &&
    s.handler?.setpointC === 4 &&
    s.handler?.sampleForwarded === true &&
    s.handler?.readyForKitchenService === true;
  return {
    app,
    storage,
    permissions,
    service,
  };
}
