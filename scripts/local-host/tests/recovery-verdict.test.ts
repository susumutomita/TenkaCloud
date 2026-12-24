import { expect, test } from "bun:test";
import type { RecoveryObservation } from "../../../packages/portal-contracts/src/divisions";
import {
  finishedMinutes,
  judgeRecovery,
  RECOVERY_MINUTES,
  recoveryObservation,
} from "../recovery-verdict";

const services = ["frontend", "api"];
const minutes = { firstMinute: 100, lastMinute: 109 };
const healthy = (minute: number, change: Partial<RecoveryObservation> = {}) => ({
  minute,
  checkedAt: new Date(minute * 60_000).toISOString(),
  generation: "one",
  services: { frontend: true, api: true },
  ownServer: true,
  ...change,
});
const run = (first: number, last: number): RecoveryObservation[] =>
  Array.from({ length: last - first + 1 }, (_unused, index) => healthy(first + index));
const judge = (observations: readonly RecoveryObservation[], window = minutes) =>
  judgeRecovery({ problemId: "battle", services, minutes: window, observations });

test("only an unbroken run up to the latest finished minute is a recovery", () => {
  const judged = judge(run(105, 109));
  expect(judged).toMatchObject({
    verdict: "recovered",
    healthyMinutes: RECOVERY_MINUTES,
    ...minutes,
  });
  expect(judged.observations.map((entry) => entry.minute)).toEqual([105, 106, 107, 108, 109]);
  // The same run is no longer current one unobserved minute later.
  expect(judge(run(104, 108)).verdict).toBe("insufficient");
});

test.each([
  ["nothing was observed", [], "insufficient", 0],
  ["one healthy minute after silence", [healthy(109)], "insufficient", 1],
  ["one missing minute inside the run", [...run(104, 106), ...run(108, 109)], "insufficient", 2],
  [
    "one healthy minute after a stop",
    [...run(104, 107), healthy(108, { services: { frontend: false, api: false } }), healthy(109)],
    "unstable",
    1,
  ],
  [
    "every service stopped",
    [...run(104, 108), healthy(109, { services: { frontend: false, api: false } })],
    "down",
    0,
  ],
  [
    "one service stopped",
    [...run(104, 108), healthy(109, { services: { frontend: true, api: false } })],
    "down",
    0,
  ],
  [
    "a service the host never reported",
    run(105, 109).map((entry) => ({ ...entry, services: { frontend: true } })),
    "down",
    0,
  ],
  [
    "a redeploy inside the run",
    [...run(105, 107).map((entry) => ({ ...entry, generation: "zero" })), ...run(108, 109)],
    "unstable",
    2,
  ],
] as const)("%s is not a recovery", (_name, observations, verdict, healthyMinutes) => {
  expect(judge(observations)).toMatchObject({ verdict, healthyMinutes });
});

test("an observation of another server is a violation whatever the other minutes say", () => {
  const judged = judge([healthy(101, { ownServer: false }), ...run(105, 109)]);
  expect(judged.verdict).toBe("violation");
  expect(judged.observations.map((entry) => entry.minute)).toEqual([101]);
  // Rows outside the play window are not evidence either way.
  expect(judge([healthy(99, { ownServer: false }), ...run(105, 109)]).verdict).toBe("recovered");
});

test("minutes before the start never complete a run, and no service means no verdict", () => {
  expect(judge(run(95, 109), { firstMinute: 107, lastMinute: 109 })).toMatchObject({
    verdict: "insufficient",
    healthyMinutes: 3,
  });
  expect(
    judgeRecovery({ problemId: "battle", services: [], minutes, observations: run(100, 109) })
      .verdict,
  ).toBe("insufficient");
  expect(
    judgeRecovery({ problemId: "battle", services, minutes: undefined, observations: [] }).verdict,
  ).toBe("insufficient");
});

test("the evidence a judgement returns judges the same way again", () => {
  for (const observations of [
    run(100, 109),
    [...run(100, 104), ...run(106, 109)],
    [...run(100, 108), healthy(109, { services: { frontend: false, api: true } })],
    [...run(100, 107).map((entry) => ({ ...entry, generation: "zero" })), ...run(108, 109)],
    [healthy(103, { ownServer: false }), ...run(104, 109)],
  ]) {
    const judged = judge(observations);
    expect(judge(judged.observations, judged)).toEqual(judged);
  }
});

test("only whole minutes of play count, and the end or a scoring lock closes the window", () => {
  const at = (time: string) => Date.parse(`2026-11-03T${time}Z`);
  const minute = (time: string) => at(time) / 60_000;
  const event = { startsAt: "2026-11-03T00:00:30Z", scoringLocked: false };
  expect(finishedMinutes({ scoringLocked: false }, at("00:05:00"))).toBeUndefined();
  expect(finishedMinutes(event, at("00:10:59"))).toEqual({
    firstMinute: minute("00:01:00"),
    lastMinute: minute("00:09:00"),
  });
  expect(
    finishedMinutes({ ...event, endsAt: "2026-11-03T00:08:00Z" }, at("05:00:00"))?.lastMinute,
  ).toBe(minute("00:07:00"));
  expect(
    finishedMinutes(
      { ...event, scoringLocked: true, scoringLockedAt: "2026-11-03T00:06:30Z" },
      at("05:00:00"),
    )?.lastMinute,
  ).toBe(minute("00:05:00"));
});

test("a service counts only when its registration and the server itself both answered", () => {
  const row = {
    eventId: "event",
    teamId: "team",
    problemId: "battle",
    minute: 100,
    generation: "one",
    checkedAt: "2026-11-03T00:00:00.000Z",
    scoreDelta: 100,
    endpointsHealth: JSON.stringify({ frontend: { ok: true }, api: { ok: true } }),
    hostHintHealth: { frontend: false, api: true, checkedAt: "2026-11-03T00:00:00.000Z" },
  };
  expect(recoveryObservation({ ...row, ownServer: true })).toMatchObject({
    services: { frontend: false, api: true },
    ownServer: true,
  });
  // A row written before the host recorded this is not proof that the server was the team's own.
  expect(recoveryObservation(row).ownServer).toBe(false);
  expect(recoveryObservation({ ...row, hostHintHealth: undefined }).services).toEqual({
    frontend: false,
    api: false,
  });
});
