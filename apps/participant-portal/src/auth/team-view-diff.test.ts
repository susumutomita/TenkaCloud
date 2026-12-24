import { describe, expect, it } from "vitest";
import type {
  LeaderboardResponse,
  ParticipantProblemView,
  ParticipantTeamView,
  TeamDivisionView,
} from "../api/portal-client";
import { leaderboardIsUnchanged, viewIsUnchanged } from "./team-view-diff";

function problem(overrides: Partial<ParticipantProblemView> = {}): ParticipantProblemView {
  return {
    problemId: "ac26-w1-underconstraint",
    title: "Underconstraint",
    status: "READY",
    score: 0,
    ...overrides,
  } as ParticipantProblemView;
}

function view(problems: readonly ParticipantProblemView[]): ParticipantTeamView {
  return { team: { teamName: "alpha" }, problems } as unknown as ParticipantTeamView;
}

describe("viewIsUnchanged", () => {
  it("treats an identical view as unchanged", () => {
    const lifecycle = { status: "stopped" } as const;
    expect(viewIsUnchanged(view([problem({ lifecycle })]), view([problem({ lifecycle })]))).toBe(
      true,
    );
  });

  // Issue #2845: the refetch fired right after Start changes nothing else, so
  // missing any of these made the whole transition invisible to React.
  it.each([
    ["status", { status: "starting" } as const],
    ["lastError", { status: "error", lastError: "compose build failed" } as const],
    ["cleanupRequired", { status: "error", cleanupRequired: true } as const],
    ["runtimeKind", { status: "stopped", runtimeKind: "simulated-cloud" } as const],
  ])("detects a change confined to lifecycle.%s", (_field, next) => {
    const prev = view([problem({ lifecycle: { status: "stopped" } })]);
    expect(viewIsUnchanged(prev, view([problem({ lifecycle: next })]))).toBe(false);
  });

  it("detects lifecycle appearing or disappearing entirely", () => {
    const without = view([problem()]);
    const with_ = view([problem({ lifecycle: { status: "stopped" } })]);
    expect(viewIsUnchanged(without, with_)).toBe(false);
    expect(viewIsUnchanged(with_, without)).toBe(false);
  });
});

describe("divisions (#3591)", () => {
  const division = {
    division: "ai",
    actor: "human",
    readOnly: true,
    agentModel: "shared-model",
    agentBudget: "5 USD",
    instruction: { open: true },
    recovery: [{ problemId: "p", verdict: "insufficient", healthyMinutes: 0, requiredMinutes: 5 }],
  } as const;
  const inDivision = (over: Partial<TeamDivisionView> = {}): ParticipantTeamView => ({
    ...view([problem()]),
    division: { ...division, ...over },
  });

  it.each<Partial<TeamDivisionView>>([
    { instruction: { open: false, sentAt: "2026-07-27T00:00:00Z" } },
    { readOnly: false },
    {
      recovery: [{ problemId: "p", verdict: "recovered", healthyMinutes: 5, requiredMinutes: 5 }],
    },
  ])("applies a refetch that changes only the division: %o", (over) => {
    expect(viewIsUnchanged(inDivision(), inDivision())).toBe(true);
    expect(viewIsUnchanged(inDivision(), inDivision(over))).toBe(false);
  });

  it("applies a refetch that changes only another division's ranking", () => {
    const entry = {
      rank: 1,
      teamId: "other",
      teamName: "Other",
      score: 100,
      completedProblems: 1,
      totalProblems: 1,
      isMyTeam: false,
    };
    const board = (score: number): LeaderboardResponse => ({
      eventId: "event",
      division: "ai",
      entries: [],
      otherDivisions: [{ division: "pair", entries: [{ ...entry, score }] }],
    });
    expect(leaderboardIsUnchanged(board(100), board(100))).toBe(true);
    expect(leaderboardIsUnchanged(board(100), board(200))).toBe(false);
  });
});
