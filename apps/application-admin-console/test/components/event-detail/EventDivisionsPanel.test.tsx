import type { RecoveryJudgement, RecoveryVerdict } from "@tenkacloud/portal-contracts";
import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { EventDetail, TeamSummary } from "../../../src/api/events-client";
import { EventDivisionsPanel } from "../../../src/components/event-detail/EventDivisionsPanel";

const t = (key: string, params?: Readonly<Record<string, string | number>>) =>
  params ? `${key}|${JSON.stringify(params)}` : key;

function judgement(verdict: RecoveryVerdict, ownServer = true): RecoveryJudgement {
  return {
    problemId: "recovery-battle",
    verdict,
    healthyMinutes: 2,
    requiredMinutes: 5,
    firstMinute: 1,
    lastMinute: 2,
    observations: [
      {
        minute: 2,
        checkedAt: "2026-11-03T00:02:10.000Z",
        generation: "first",
        services: { frontend: true, api: false },
        ownServer,
      },
    ],
  };
}

function detail(teams: readonly TeamSummary[], divided = true): EventDetail {
  const summary: EventDetail = {
    eventId: "event-1",
    name: "Recovery",
    status: "READY",
    teamCount: teams.length,
    problemCount: 1,
    createdAt: "2026-11-03T00:00:00.000Z",
    updatedAt: "2026-11-03T00:00:00.000Z",
    expiresAt: 0,
    teams: [...teams],
    problems: [],
    deploymentsByProblem: {},
  };
  return divided
    ? { ...summary, divisions: { agentModel: "shared model", agentBudget: "10 USD" } }
    : summary;
}

describe("EventDivisionsPanel (#3591)", () => {
  it("shows the shared conditions and each division's verdict with the evidence behind it", () => {
    render(
      <EventDivisionsPanel
        t={t}
        detail={detail([
          {
            teamId: "1",
            internalSlug: "bots",
            division: "ai",
            instructionSentAt: "2026-11-03T00:00:00.000Z",
            recovery: [judgement("violation", false)],
          },
          { teamId: "2", internalSlug: "quiet", division: "ai", recovery: [judgement("down")] },
          {
            teamId: "3",
            internalSlug: "people",
            displayName: "People",
            division: "human",
            recovery: [{ ...judgement("insufficient"), observations: [] }],
          },
        ])}
      />,
    );
    expect(screen.getByText("shared model")).toBeInTheDocument();
    expect(screen.getByText("10 USD")).toBeInTheDocument();
    expect(screen.getByText("divisions.unverified_note")).toBeInTheDocument();

    const people = within(screen.getByRole("table", { name: "divisions.name_human" }));
    expect(people.getByText("People")).toBeInTheDocument();
    expect(people.getByText("divisions.verdict_insufficient")).toBeInTheDocument();
    expect(people.getByText("divisions.observations_empty")).toBeInTheDocument();
    expect(people.queryByText("divisions.col_instruction")).not.toBeInTheDocument();

    const agents = within(screen.getByRole("table", { name: "divisions.name_ai" }));
    expect(agents.queryByText("People")).not.toBeInTheDocument();
    expect(agents.getByText("divisions.verdict_violation")).toBeInTheDocument();
    expect(agents.getByText("divisions.verdict_down")).toBeInTheDocument();
    expect(agents.getByText(/^divisions\.instruction_sent\|/u)).toBeInTheDocument();
    expect(agents.getByText("divisions.instruction_not_sent")).toBeInTheDocument();
    expect(agents.getAllByText(/service_ok\|\{"service":"frontend"\}/u)).toHaveLength(2);
    expect(agents.getAllByText(/service_failed\|\{"service":"api"\}/u)).toHaveLength(2);
    expect(agents.getAllByText(/divisions\.not_own_server/u)).toHaveLength(1);
    expect(screen.queryByRole("table", { name: "divisions.name_pair" })).not.toBeInTheDocument();
  });

  it("stays out of an event without divisions", () => {
    const { container } = render(
      <EventDivisionsPanel t={t} detail={detail([{ teamId: "1", internalSlug: "a" }], false)} />,
    );
    expect(container).toBeEmptyDOMElement();
  });
});
