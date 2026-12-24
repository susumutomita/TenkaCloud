import type {
  RecoveryJudgement,
  RecoveryObservation,
  RecoveryVerdict,
} from "../../packages/portal-contracts/src/divisions";
import type { HostedEvent, UptimeObservation } from "./model";

/** A service that answers once is not a recovery; five minutes in a row is. */
export const RECOVERY_MINUTES = 5;
const MINUTE_MS = 60_000;

/** The whole minutes of play that are already over, both ends included. */
export interface FinishedMinutes {
  readonly firstMinute: number;
  readonly lastMinute: number;
}

export function finishedMinutes(
  event: Pick<HostedEvent, "startsAt" | "endsAt" | "scoringLocked" | "scoringLockedAt">,
  now: number,
): FinishedMinutes | undefined {
  if (!event.startsAt) return undefined;
  // Observation stops at the end and while scoring is locked, so later minutes are not gaps.
  const until = Math.min(
    now,
    event.endsAt ? Date.parse(event.endsAt) : now,
    event.scoringLocked && event.scoringLockedAt ? Date.parse(event.scoringLockedAt) : now,
  );
  return {
    firstMinute: Math.ceil(Date.parse(event.startsAt) / MINUTE_MS),
    lastMinute: Math.floor(until / MINUTE_MS) - 1,
  };
}

/** A service counts as answering only when both its registration and the server itself did. */
export function recoveryObservation(row: UptimeObservation): RecoveryObservation {
  const endpoints = JSON.parse(row.endpointsHealth) as Record<string, { ok?: unknown }>;
  const server: Record<string, unknown> = { ...row.hostHintHealth };
  return {
    minute: row.minute,
    checkedAt: row.checkedAt,
    generation: row.generation,
    services: Object.fromEntries(
      Object.entries(endpoints).map(([slot, health]) => [
        slot,
        health.ok === true && server[slot] === true,
      ]),
    ),
    ownServer: row.ownServer === true,
  };
}

/**
 * Walk back from the latest finished minute. Whatever stops the walk names the verdict, so a
 * missing minute, a full stop or one healthy minute can never read as a recovery.
 */
export function judgeRecovery(input: {
  readonly problemId: string;
  /** Every service of the problem; one the host never reported counts as failed. */
  readonly services: readonly string[];
  readonly minutes: FinishedMinutes | undefined;
  readonly observations: readonly RecoveryObservation[];
}): RecoveryJudgement {
  const minutes = input.minutes ?? { firstMinute: 0, lastMinute: -1 };
  const inPlay = input.observations.filter(
    (entry) => entry.minute >= minutes.firstMinute && entry.minute <= minutes.lastMinute,
  );
  const foreign = inPlay.filter((entry) => !entry.ownServer);
  const used: RecoveryObservation[] = [];
  const result = (verdict: RecoveryVerdict, healthyMinutes: number): RecoveryJudgement => ({
    problemId: input.problemId,
    verdict,
    healthyMinutes,
    requiredMinutes: RECOVERY_MINUTES,
    ...minutes,
    observations: foreign.length ? foreign : used,
  });
  if (foreign.length) return result("violation", 0);
  if (!input.services.length) return result("insufficient", 0);
  const byMinute = new Map(inPlay.map((entry) => [entry.minute, entry]));
  for (let healthy = 0; healthy < RECOVERY_MINUTES; healthy += 1) {
    const observed = byMinute.get(minutes.lastMinute - healthy);
    if (!observed) return result("insufficient", healthy);
    used.unshift(observed);
    if (!input.services.every((service) => observed.services[service] === true))
      return result(healthy === 0 ? "down" : "unstable", healthy);
    if (observed.generation !== used.at(-1)?.generation) return result("unstable", healthy);
  }
  return result("recovered", RECOVERY_MINUTES);
}
