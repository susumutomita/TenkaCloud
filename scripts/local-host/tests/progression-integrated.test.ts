import { afterEach, expect, test } from "bun:test";
import {
  legacyAuditSnapshot,
  rejectLegacyAuditWrites,
  seedLegacyAudit,
} from "./audit-retirement-fixture";
import { fakeFlag } from "./fake-aws";
import { createParticipantAwsFixture } from "./participant-aws-fixture";
import { progressionFixture } from "./progression-fixture";

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const close of cleanups.splice(0)) await close();
});
const config = {
  gateProblemId: "hello-world",
  unlockTargetIds: ["crypto-battle"],
  defaultPolicy: "required",
  completionBonus: 50,
};
async function fixture() {
  const f = await progressionFixture();
  cleanups.push(f.close);
  const event = await f.create();
  const team = event.teams[0];
  if (!team) throw new Error("Missing team");
  return { f, event, team, path: `/events/${event.eventId}/progression-gate` };
}

test("gate policy writes need an organizer session and are atomic, including canonical paths", async () => {
  const { f, event, path } = await fixture();
  seedLegacyAudit(f.store);
  rejectLegacyAuditWrites(f.store);
  const legacy = legacyAuditSnapshot(f.store);
  expect((await f.flag(true)).status).toBe(200);
  expect((await f.request(path, "GET", undefined, "invalid")).status).toBe(401);
  expect((await f.request(path, "PUT", config, "invalid")).status).toBe(401);
  expect((await f.request(path, "GET")).status).toBe(200);
  expect((await f.request(path, "PUT", config)).status).toBe(200);
  f.store.database.exec(
    "CREATE TRIGGER fail_gate BEFORE UPDATE ON host_events BEGIN SELECT RAISE(ABORT, 'test gate persistence failure'); END;",
  );
  for (const route of [
    path,
    path.replace("progression-gate", "%70rogression-gate"),
    path.replace("/events/", "/events//"),
  ])
    expect((await f.request(route, "PUT", { ...config, completionBonus: 900 })).status).toBe(500);
  expect((await f.request(path, "DELETE")).status).toBe(500);
  expect(f.store.event(event.eventId).progressionGate).toMatchObject({ completionBonus: 50 });
  f.store.database.exec("DROP TRIGGER fail_gate");
  expect((await f.request(path, "DELETE")).status).toBe(200);
  expect(f.store.event(event.eventId).progressionGate).toBeUndefined();
  expect(legacyAuditSnapshot(f.store)).toEqual(legacy);
});

test("gate bonus projects the signed ledger once instead of adding to a floored total", async () => {
  const { f, event, team, path } = await fixture();
  seedLegacyAudit(f.store);
  rejectLegacyAuditWrites(f.store);
  const legacy = legacyAuditSnapshot(f.store);
  await f.flag(true);
  await f.request(path, "PUT", config);
  for (let attempt = 0; attempt < 21; attempt++) {
    const wrong = await f.request(
      "/portal/me/submit-flag",
      "POST",
      { problemId: "hello-world", flag: `wrong-${attempt}` },
      team.teamLoginKey,
    );
    expect(wrong.status).toBe(200);
    expect(wrong.body.totalScore).toBe(0);
  }
  const job = f.store
    .jobs(event.eventId, team.teamId)
    .find((job) => job.problemId === "hello-world");
  if (!job) throw new Error("Missing job");
  const stack = JSON.parse(job.unit ?? "{}").stackName as string;
  const solved = await f.request(
    "/portal/me/submit-flag",
    "POST",
    { problemId: "hello-world", flag: fakeFlag(stack) },
    team.teamLoginKey,
    "signed-ledger-bonus",
  );
  expect(solved.status).toBe(200);
  expect(solved.body.totalScore).toBe(45);
  expect(f.store.team(team.teamId).score).toBe(45);
  expect(
    f.store.team(team.teamId).scoreEvents.filter((entry) => entry.source === "gate_bonus"),
  ).toHaveLength(1);
  await f.restart();
  expect(f.store.team(team.teamId).score).toBe(45);
  const replay = await f.request(
    "/portal/me/submit-flag",
    "POST",
    { problemId: "hello-world", flag: fakeFlag(stack) },
    team.teamLoginKey,
    "signed-ledger-bonus",
  );
  expect(replay.body.totalScore).toBe(45);
  expect(legacyAuditSnapshot(f.store)).toEqual(legacy);
});

for (const stage of ["initial", "competitor", "participant_viewer", "console"] as const) {
  test(`a gate change at ${stage} withholds pending AWS console credentials`, async () => {
    const f = await createParticipantAwsFixture();
    cleanups.push(f.close);
    const event = f.store.event(f.eventId);
    const problem = event.problems[0];
    if (!problem) throw new Error("Missing problem");
    f.store.putEvent({
      ...event,
      problems: [...event.problems, { ...problem, problemId: "gate" }],
      progressionGate: {
        gateProblemId: "gate",
        unlockTargetIds: [problem.problemId],
        defaultPolicy: "required",
      },
    });
    if (stage === "initial") f.store.setFeatureFlag("challengePrerequisiteGate", true);
    else
      f.controls.before = async (current) => {
        if (current === stage) f.store.setFeatureFlag("challengePrerequisiteGate", true);
      };
    const denied = await f.access();
    expect(denied.status).toBe(409);
    expect(denied.body.error).toBe("challenge_prerequisite_not_met");
    expect(denied.body.loginUrl).toBeUndefined();
    expect(denied.body.credentials).toBeUndefined();
    if (stage === "initial") expect(f.calls).toHaveLength(0);
  });
}
