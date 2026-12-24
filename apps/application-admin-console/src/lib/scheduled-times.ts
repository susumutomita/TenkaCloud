import type { EventDetail } from "../api/events-client";

/**
 * The instants at which a clock on the wall of this device shows `date` (YYYY-MM-DD) and `time`
 * (HH:mm): none where daylight saving time skips it, two where the clock is turned back over it.
 */
export function instantsOf(date: string, time: string): readonly Date[] {
  const wall = `${date}T${time}`;
  const near = new Date(`${wall}:00`);
  if (Number.isNaN(near.getTime())) return [];
  const pad = (value: number, digits = 2) => String(value).padStart(digits, "0");
  const shown = (at: Date) =>
    `${pad(at.getFullYear(), 4)}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}T${pad(at.getHours())}:${pad(at.getMinutes())}`;
  const found: Date[] = [];
  // Zones move their clocks by at most two hours, in steps of half an hour.
  for (let halfHours = -4; halfHours <= 4; halfHours += 1) {
    const at = new Date(near.getTime() + halfHours * 30 * 60_000);
    if (shown(at) === wall) found.push(at);
  }
  return found;
}

/** The IANA name of the time zone of this device, in which times are picked. */
export function deviceTimeZone(): string {
  return new Intl.DateTimeFormat().resolvedOptions().timeZone;
}

/** A stored time as the people of `timeZone` read it, or undefined if this browser cannot tell. */
export function inTimeZone(iso: string, timeZone: string | undefined): string | undefined {
  if (!timeZone) return undefined;
  try {
    const text = new Intl.DateTimeFormat(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
      timeZone,
    }).format(new Date(iso));
    return `${text} (${timeZone})`;
  } catch (error) {
    // The database of zones of this browser may be older than the one the zone was chosen from.
    if (error instanceof RangeError) return undefined;
    throw error;
  }
}

/** The teams without a running environment for every problem. */
export function unreadyTeams(
  detail: Pick<EventDetail, "teams" | "problems" | "deploymentsByProblem">,
): readonly string[] {
  const ready = (teamId: string) =>
    detail.problems.every((problem) =>
      (detail.deploymentsByProblem[problem.problemId] ?? []).some(
        (deployment) =>
          deployment.teamId === teamId &&
          deployment.status === "COMPLETE" &&
          deployment.operation === undefined,
      ),
    );
  return detail.teams
    .filter((team) => !ready(team.teamId))
    .map((team) => team.displayName ?? team.internalSlug);
}

/**
 * When a match that begins now ends, unless its organizer says otherwise. One whose start did not
 * happen stays as long as it was.
 */
export function reservedEnd(
  { endsAt, heldStart }: Pick<EventDetail, "endsAt" | "heldStart">,
  nowMs: number,
): string | undefined {
  if (endsAt || !heldStart?.endsAt) return endsAt;
  const length = Date.parse(heldStart.endsAt) - Date.parse(heldStart.startsAt);
  return new Date(nowMs + length).toISOString();
}
