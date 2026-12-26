import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { EventDetail } from "../../../src/api/events-client";
import type { AppConfig } from "../../../src/config";
import type {
  EventOperations,
  EventTabContentProps,
} from "../../../src/pages/event-detail/tab-content-props";
import {
  GateTab,
  isEventTabId,
  NotificationsTab,
  ProblemsTab,
  readTabFromHash,
  ScheduleTab,
  ScoreboardTab,
  TeamsTab,
} from "../../../src/pages/event-detail/tabs";

/**
 * event-detail/tabs: tab id 判定 (isEventTabId) / URL hash からの初期 tab (readTabFromHash) と、
 * 各 thin tab wrapper (Schedule/Problems/Teams/Scoreboard/Notifications) の panel 配線・callback を
 * pin する。 子 panel は callback を expose する stub に差し替えて wiring を検証。
 */
vi.mock("../../../src/components/event-detail/EventSchedulePanel", () => ({
  // biome-ignore lint/suspicious/noExplicitAny: stub props。
  EventSchedulePanel: (p: any) => (
    <div data-testid="schedule-panel">
      <button type="button" onClick={p.onEndNowSchedule}>
        end-now
      </button>
      <button type="button" onClick={p.onOpenEndsAtModal}>
        open-ends
      </button>
      <button type="button" onClick={p.onOpenScheduleModal}>
        open-schedule
      </button>
      <button type="button" onClick={p.onOpenTeardownModal}>
        open-teardown
      </button>
      <button type="button" onClick={p.onOpenDeployModal}>
        open-deploy
      </button>
      <button type="button" onClick={() => p.onBulkDeploy()}>
        bulk-deploy
      </button>
      <button type="button" onClick={p.onConfirmTeardown}>
        confirm-teardown
      </button>
      <button type="button" onClick={p.onSaveFreezeMinutes}>
        save-freeze
      </button>
      <button type="button" onClick={() => p.onStartNow(20)}>
        start-now
      </button>
      <button type="button" onClick={() => p.onUpdateFreezeMinutes("9")}>
        update-freeze
      </button>
      {p.automatic && (
        <div data-testid="automatic" data-busy={p.automatic.inFlight}>
          <button type="button" onClick={p.automatic.onPickDeploy}>
            pick-deploy
          </button>
          <button type="button" onClick={p.automatic.onPickTeardown}>
            pick-teardown
          </button>
          <button type="button" onClick={() => p.automatic.onClear("deployAt")}>
            clear-deploy
          </button>
        </div>
      )}
    </div>
  ),
}));
vi.mock("../../../src/components/event-detail/EventProblemSetPanel", () => ({
  EventProblemSetPanel: () => <div data-testid="problemset-panel" />,
}));
vi.mock("../../../src/components/event-detail/EventParticipantsPanel", () => ({
  EventParticipantsPanel: () => <div data-testid="participants-panel" />,
}));
vi.mock("../../../src/components/event-detail/EventTeamsPanel", () => ({
  EventTeamsPanel: () => <div data-testid="teams-panel" />,
}));
vi.mock("../../../src/components/TeamScoreEventsPanel", () => ({
  TeamScoreEventsPanel: () => <div data-testid="score-events-panel" />,
}));
vi.mock("../../../src/components/TeamRankingPanel", () => ({
  TeamRankingPanel: (p: { division?: string; teams: readonly { teamId: string }[] }) => (
    <div data-testid="ranking-panel" data-division={p.division}>
      {p.teams.map((team) => team.teamId).join(",")}
    </div>
  ),
}));
vi.mock("../../../src/components/event-detail/EventNotificationsPanel", () => ({
  // biome-ignore lint/suspicious/noExplicitAny: stub props。
  EventNotificationsPanel: (p: any) => (
    <button type="button" data-testid="notify-open" onClick={p.onOpen}>
      notify
    </button>
  ),
}));
// [#2283] Progression / Gate (Advanced) tab の thin wrapper 配線検証用 stub。
vi.mock("../../../src/components/event-detail/EventProgressionGatePanel", () => ({
  // biome-ignore lint/suspicious/noExplicitAny: stub props。
  EventProgressionGatePanel: (p: any) => (
    <button type="button" data-testid="gate-refresh" onClick={p.onRefresh}>
      gate
    </button>
  ),
}));

const operations = (over: Partial<EventOperations> = {}): EventOperations =>
  ({
    bulkInFlight: null,
    endsAtInFlight: false,
    freezeMinutesInFlight: false,
    freezeMinutesInput: "",
    scheduleInFlight: null,
    deployScheduleInFlight: false,
    teardownInFlight: false,
    handleBulkDeploy: vi.fn(),
    handleEndNowSchedule: vi.fn(),
    setConfirmTeardown: vi.fn(),
    setEndsAtModalOpen: vi.fn(),
    setScheduleModalOpen: vi.fn(),
    setTeardownModalOpen: vi.fn(),
    setDeployScheduleModalOpen: vi.fn(),
    handleSaveFreezeMinutes: vi.fn(),
    handleStartNow: vi.fn(),
    setFreezeMinutesInput: vi.fn(),
    setNotifyModalOpen: vi.fn(),
    ...over,
  }) as unknown as EventOperations;
const props = (over: Partial<EventTabContentProps> = {}): EventTabContentProps =>
  ({
    apiClient: {} as never,
    canMutateTenant: true,
    config: {} as never,
    counts: { completeCount: 0, totalDeployCount: 0 } as never,
    detail: { eventId: "e1", problems: [] } as unknown as EventDetail,
    manualRefresh: vi.fn(),
    manualRefreshInFlight: false,
    operations: operations(),
    t: (k: string) => k,
    wizard: null,
    ...over,
  }) as EventTabContentProps;

afterEach(() => vi.clearAllMocks());

describe("isEventTabId", () => {
  it("should accept known tab ids and reject others", () => {
    expect(isEventTabId("schedule")).toBe(true);
    expect(isEventTabId("overview")).toBe(true);
    // [#2283] Progression / Gate (Advanced) tab。
    expect(isEventTabId("gate")).toBe(true);
    expect(isEventTabId("bogus")).toBe(false);
  });
});

describe("readTabFromHash", () => {
  it("should default to overview for empty / unmatched / invalid hashes", () => {
    expect(readTabFromHash("")).toBe("overview");
    expect(readTabFromHash("#other=1")).toBe("overview");
    expect(readTabFromHash("#tab=bogus")).toBe("overview");
  });

  it("should read a valid tab id from the hash (with trailing params)", () => {
    expect(readTabFromHash("#tab=schedule")).toBe("schedule");
    expect(readTabFromHash("#tab=notifications&foo=bar")).toBe("notifications");
    expect(readTabFromHash("#tab=gate")).toBe("gate");
  });
});

describe("tab wrappers", () => {
  it("should wire ScheduleTab callbacks to operations", () => {
    const ops = operations();
    render(<ScheduleTab {...props({ operations: ops })} />);
    fireEvent.click(screen.getByText("end-now"));
    expect(ops.handleEndNowSchedule).toHaveBeenCalled();
    fireEvent.click(screen.getByText("open-ends"));
    expect(ops.setEndsAtModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("open-schedule"));
    expect(ops.setScheduleModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("open-teardown"));
    expect(ops.setTeardownModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("open-deploy"));
    expect(ops.setDeployScheduleModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("bulk-deploy"));
    expect(ops.handleBulkDeploy).toHaveBeenCalled();
    fireEvent.click(screen.getByText("confirm-teardown"));
    expect(ops.setConfirmTeardown).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("save-freeze"));
    expect(ops.handleSaveFreezeMinutes).toHaveBeenCalled();
    fireEvent.click(screen.getByText("start-now"));
    expect(ops.handleStartNow).toHaveBeenCalledWith(20);
    fireEvent.click(screen.getByText("update-freeze"));
    expect(ops.setFreezeMinutesInput).toHaveBeenCalledWith("9");
  });

  it("lets a service that keeps the times itself change them one by one", () => {
    const ops = operations({ teardownInFlight: true, handleClearSchedule: vi.fn() });
    const config: AppConfig = {
      cognitoDomain: "",
      cognitoClientId: "local-host",
      redirectUri: "",
      scope: "",
      tenantId: "local-host",
      tenantName: "TenkaCloud",
      apiBaseUrl: "/api",
      samlIdpDirectory: {},
      features: {
        samlSso: false,
        nonAwsRuntime: false,
        redTeam: false,
        challengePrerequisiteGate: false,
      },
      mode: "local-host",
      organizations: { keys: false },
    };
    render(<ScheduleTab {...props({ operations: ops, config })} />);
    expect(screen.getByTestId("automatic")).toHaveAttribute("data-busy", "true");
    fireEvent.click(screen.getByText("pick-deploy"));
    expect(ops.setDeployScheduleModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("pick-teardown"));
    expect(ops.setTeardownModalOpen).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByText("clear-deploy"));
    expect(ops.handleClearSchedule).toHaveBeenCalledWith("deployAt");
  });

  it("should render the problems and teams panels", () => {
    render(<ProblemsTab {...props()} />);
    expect(screen.getByTestId("problemset-panel")).toBeInTheDocument();
    render(<TeamsTab {...props()} />);
    expect(screen.getByTestId("participants-panel")).toBeInTheDocument();
    expect(screen.getByTestId("teams-panel")).toBeInTheDocument();
  });

  it("should render scoreboard panels only when score events exist", () => {
    const withScores = render(
      <ScoreboardTab
        {...props({ detail: { teams: [], scoreEventsByTeam: [] } as unknown as EventDetail })}
      />,
    );
    expect(screen.getByTestId("score-events-panel")).toBeInTheDocument();
    expect(screen.getByTestId("ranking-panel")).toBeInTheDocument();
    withScores.unmount();
    render(
      <ScoreboardTab
        {...props({
          detail: { teams: [], scoreEventsByTeam: undefined } as unknown as EventDetail,
        })}
      />,
    );
    expect(screen.queryByTestId("ranking-panel")).not.toBeInTheDocument();
  });

  it("should wire NotificationsTab open to operations", () => {
    const ops = operations();
    render(<NotificationsTab {...props({ operations: ops })} />);
    fireEvent.click(screen.getByTestId("notify-open"));
    expect(ops.setNotifyModalOpen).toHaveBeenCalledWith(true);
  });

  it("should wire GateTab refresh to manualRefresh (#2283)", () => {
    const manualRefresh = vi.fn();
    render(<GateTab {...props({ manualRefresh })} />);
    fireEvent.click(screen.getByTestId("gate-refresh"));
    expect(manualRefresh).toHaveBeenCalled();
  });
});

it("shows authoritative totals with an explicit unavailable-history notice instead of an empty chart", () => {
  render(
    <ScoreboardTab
      {...props({
        detail: {
          teams: [],
          scoreEventsByTeam: [{ teamId: "t1", teamName: "Alpha", projectedTotal: 75, events: [] }],
          scoreHistoryAvailable: false,
        } as unknown as EventDetail,
      })}
    />,
  );
  expect(screen.getByTestId("ranking-panel")).toBeInTheDocument();
  expect(screen.queryByTestId("score-events-panel")).not.toBeInTheDocument();
  expect(screen.getByText("event_detail.score_history_unavailable")).toBeInTheDocument();
});

it("ranks every division apart, so no team is compared with one operated differently (#3591)", () => {
  render(
    <ScoreboardTab
      {...props({
        detail: {
          divisions: { agentModel: "shared model", agentBudget: "10 USD" },
          teams: [
            { teamId: "t1", internalSlug: "bots", division: "ai" },
            { teamId: "t2", internalSlug: "people", division: "human" },
            { teamId: "t3", internalSlug: "more-people", division: "human" },
          ],
          scoreEventsByTeam: ["t1", "t2", "t3"].map((teamId) => ({ teamId, events: [] })),
        } as unknown as EventDetail,
      })}
    />,
  );
  expect(
    screen
      .getAllByTestId("ranking-panel")
      .map((panel) => [panel.getAttribute("data-division"), panel.textContent]),
  ).toEqual([
    ["human", "t2,t3"],
    ["ai", "t1"],
  ]);
});
