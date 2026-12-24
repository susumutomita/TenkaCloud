import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createApiClient } from "../../../src/api/client";
import type { EventDetail } from "../../../src/api/events-client";
import { EventSchedulePanel } from "../../../src/components/event-detail/EventSchedulePanel";

/** A shared service has a scheduler, which the local host does not. */
function show(detail: Partial<EventDetail>, shared = true) {
  const automatic = {
    inFlight: false,
    onPickDeploy: vi.fn(),
    onPickTeardown: vi.fn(),
    onClear: vi.fn(),
  };
  render(
    <EventSchedulePanel
      apiClient={createApiClient("https://admin.example.com/api", "acme-key")}
      automatic={shared ? automatic : undefined}
      bulkInFlight={null}
      canMutateTenant
      completeCount={0}
      deployScheduleInFlight={false}
      detail={{
        eventId: "01J00000000000000000000000",
        name: "Shared",
        status: "DRAFT",
        teamCount: 1,
        problemCount: 1,
        createdAt: "2026-09-25T00:00:00Z",
        updatedAt: "2026-09-25T00:00:00Z",
        expiresAt: 0,
        teams: [{ teamId: "A", internalSlug: "red" }],
        problems: [{ problemId: "p", defaultRegion: "local" }],
        deploymentsByProblem: {},
        ...detail,
      }}
      endsAtInFlight={false}
      freezeMinutesInFlight={false}
      freezeMinutesInput=""
      localHost
      onBulkDeploy={vi.fn()}
      onConfirmTeardown={vi.fn()}
      onEndNowSchedule={vi.fn()}
      onOpenDeployModal={vi.fn()}
      onOpenEndsAtModal={vi.fn()}
      onOpenScheduleModal={vi.fn()}
      onOpenTeardownModal={vi.fn()}
      onSaveFreezeMinutes={vi.fn()}
      onStartNow={vi.fn()}
      onUpdateFreezeMinutes={vi.fn()}
      scheduleInFlight={null}
      teardownInFlight={false}
      totalDeployCount={0}
      t={(key, values) => (values ? `${key} ${Object.values(values).join(" ")}` : key)}
      wizard={null}
    />,
  );
  return automatic;
}
const click = (name: string) => screen.getByRole("button", { name }).click();

describe("EventSchedulePanel on a shared service", () => {
  it("schedules a deployment and a removal, and takes them back", () => {
    const automatic = show({
      deployAt: "2027-01-01T00:00:00.000Z",
      teardownAt: "2027-01-01T06:00:00.000Z",
      timeZone: "Asia/Tokyo",
    });
    expect(screen.getByText("2027-01-01T00:00:00.000Z")).toBeInTheDocument();
    expect(screen.getAllByText(/\(Asia\/Tokyo\)/u)).toHaveLength(2);
    click("event_detail.deploy_at_choose");
    click("event_detail.teardown_at_choose");
    expect(automatic.onPickDeploy).toHaveBeenCalledOnce();
    expect(automatic.onPickTeardown).toHaveBeenCalledOnce();
    for (const button of screen.getAllByRole("button", { name: "event_detail.schedule_clear" })) {
      button.click();
    }
    expect(automatic.onClear.mock.calls).toEqual([["deployAt"], ["teardownAt"]]);
    expect(screen.queryByText("local_host.no_schedules")).toBeNull();
  });

  it("schedules no deployment of what is deployed already", () => {
    show({ status: "READY" });
    expect(screen.queryByText("event_detail.deploy_at_none")).toBeNull();
    expect(screen.getByText("event_detail.teardown_at_none")).toBeInTheDocument();
  });

  it("explains a start on hold and a refused operation", () => {
    show({
      status: "DEPLOYING",
      heldStart: { startsAt: "2027-01-01T00:00:00.000Z" },
      scheduleError: {
        operation: "teardown",
        since: "2027-01-01T01:00:00.000Z",
        message: "Being prepared.",
      },
    });
    expect(screen.getByText("event_detail.held_header")).toBeInTheDocument();
    expect(screen.getByText("event_detail.held_teams red")).toBeInTheDocument();
    expect(screen.getByText("event_detail.schedule_error_teardown")).toBeInTheDocument();
    expect(screen.getByText(/Being prepared\./u)).toBeInTheDocument();
  });

  it("offers none of it on a host without a scheduler", () => {
    show({}, false);
    expect(screen.queryByText("event_detail.deploy_at_none")).toBeNull();
    expect(screen.getByText("local_host.no_schedules")).toBeInTheDocument();
  });
});
