// Translate observed game state into the beginner HUD. No timers, commands or scoring here.
export function visibleIncident(state, practiceMode) {
  if (practiceMode || !state.twoRounds || state.phase !== "running") return null;
  const recurrence = state.checkpoints.find((event) => event.stage === "automation");
  if (!recurrence) {
    if (state.appPolicy === "restricted") return "app-fixed";
    return state.target === 4 && state.localReset ? "cooled" : "app";
  }
  if (recurrence.blocked) return "blocked";
  if (state.exposedKeyDisabled && !state.lambdaDrift && state.bucketPrivate) return "cloud-fixed";
  if (state.bucketPrivate) return "bucket-closed";
  return "cloud";
}

// The advanced exercise has no scripted recurrence. Name only what was read back:
// the live setting, and that the player has seen changes on the AWS side.
export function practiceIncident(state, awsSeen) {
  if (state.phase !== "running") return null;
  if (state.target !== 4) return "practice-hot";
  return awsSeen ? "practice-aws" : "practice-cooled";
}

// Only game events that actually reached the fridge can interrupt play.
export function incidentNotice(previous, next, action) {
  if (!next.twoRounds || next.practice || next.phase !== "running") return null;
  if (action === "start") return { kind: "app", time: "EVT-00" };
  const event = next.checkpoints.at(-1);
  if (!event || event.blocked || previous.checkpoints.length === next.checkpoints.length)
    return null;
  if (event.stage === "automation" || previous.target !== next.target)
    return {
      kind: event.stage === "automation" ? "cloud" : "app",
      time: "EVT-" + String(event.t).padStart(2, "0"),
    };
  return null;
}

export function applyIncidentPause(state, action, advance) {
  if (action === "dismiss-incident")
    return state.beginnerNotice ? { ...state, beginnerNotice: null } : state;
  if (state.beginnerNotice && action !== "start" && action !== "reset") return state;
  const next = advance(state, action);
  const note = incidentNotice(state, next, action);
  return note ? { ...next, beginnerNotice: note } : next;
}
