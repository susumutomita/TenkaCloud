import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../../../src/api/client-contract";
import type { EventDetail } from "../../../src/api/events-client";
import { EventTeamsPanel } from "../../../src/components/event-detail/EventTeamsPanel";

const mocks = vi.hoisted(() => ({ rotateTeamLoginKey: vi.fn() }));
vi.mock("../../../src/api/events-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../src/api/events-client")>();
  return { ...actual, rotateTeamLoginKey: mocks.rotateTeamLoginKey };
});

const t = (key: string, params?: Readonly<Record<string, string | number>>) =>
  params ? `${key}|${JSON.stringify(params)}` : key;
// biome-ignore lint/suspicious/noExplicitAny: 最小 team fixture。
const detail = (teams: any[], status = "DRAFT") => ({ status, teams }) as unknown as EventDetail;

afterEach(() => vi.clearAllMocks());

describe("EventTeamsPanel", () => {
  it("should render the stored team login key for an authorized operator", () => {
    render(
      <EventTeamsPanel
        detail={detail([
          {
            internalSlug: "team-a",
            displayName: "Alpha",
            awsAccountId: "111122223333",
            teamLoginKey: "KEY-A",
          },
        ])}
        apiClient={{} as never}
        canMutateTenant
        t={t}
      />,
    );
    expect(screen.getByText("team-a")).toBeInTheDocument();
    expect(screen.getByText("Alpha")).toBeInTheDocument();
    expect(screen.getByText("111122223333")).toBeInTheDocument();
    expect(screen.getByText("KEY-A")).toBeInTheDocument();
  });

  it("should show the unset / legacy fallbacks for missing fields (collapsed for RUNNING)", () => {
    render(
      <EventTeamsPanel
        detail={detail([{ internalSlug: "team-b" }], "RUNNING")} // no displayName/account/key
        t={t}
      />,
    );
    expect(screen.getByText("event_detail.teams_col_display_name_unset")).toBeInTheDocument();
    expect(screen.getByText("event_detail.teams_col_account_legacy")).toBeInTheDocument();
    expect(screen.getByText("event_detail.teams_col_login_key_unavailable")).toBeInTheDocument();
  });

  it("should render the empty state for an event with no teams", () => {
    render(<EventTeamsPanel detail={detail([])} t={t} />);
    expect(screen.getByText("event_detail.teams_empty")).toBeInTheDocument();
  });

  it("should rotate a team key and keep the replacement in the team table", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mocks.rotateTeamLoginKey.mockResolvedValue({
      kind: "ok",
      teamId: "team-1",
      teamLoginKey: "NEW-ONE-TIME-KEY",
      rotatedAt: "2026-07-15T00:00:00.000Z",
    });
    const onRefresh = vi.fn();
    render(
      <EventTeamsPanel
        apiClient={{} as never}
        canMutateTenant
        onRefresh={onRefresh}
        detail={
          {
            ...detail([{ teamId: "team-1", internalSlug: "team-a" }]),
            eventId: "event-1",
          } as EventDetail
        }
        t={t}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_action" }));
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_confirm" }));
    expect(await screen.findAllByText("NEW-ONE-TIME-KEY")).toHaveLength(2);
    expect(mocks.rotateTeamLoginKey).toHaveBeenCalledWith(expect.anything(), "event-1", "team-1");
    expect(onRefresh).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_copy" }));
    expect(writeText).toHaveBeenCalledWith("NEW-ONE-TIME-KEY");
    await screen.findByRole("button", { name: "event_detail.rotate_key_copied" });
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_done" }));
    await waitFor(() => expect(screen.getByText("NEW-ONE-TIME-KEY")).toBeInTheDocument());
  });

  it("should keep the agent key apart from the login key and rotate both (#3591)", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mocks.rotateTeamLoginKey.mockResolvedValue({
      kind: "ok",
      teamId: "team-1",
      teamLoginKey: "NEW-LOGIN",
      agentKey: "NEW-AGENT",
      rotatedAt: "2026-11-03T00:00:00.000Z",
    });
    const divided: EventDetail = {
      ...detail([
        {
          teamId: "team-1",
          internalSlug: "bots",
          division: "ai",
          teamLoginKey: "LOGIN",
          agentKey: "AGENT",
        },
        { teamId: "team-2", internalSlug: "people", division: "human", teamLoginKey: "HUMAN" },
      ]),
      eventId: "event-1",
      divisions: { agentModel: "shared model", agentBudget: "10 USD" },
    };
    const unused = vi.fn();
    const apiClient: ApiClient = {
      get: unused,
      post: unused,
      put: unused,
      patch: unused,
      del: unused,
      delJson: unused,
    };
    const view = render(<EventTeamsPanel detail={divided} t={t} />);
    // Somebody who may not manage the event sees neither key.
    expect(screen.queryByText("AGENT")).not.toBeInTheDocument();
    view.rerender(<EventTeamsPanel detail={divided} apiClient={apiClient} canMutateTenant t={t} />);
    expect(screen.getByText("divisions.name_ai")).toBeInTheDocument();
    expect(screen.getByText("divisions.name_human")).toBeInTheDocument();
    expect(screen.getByText("AGENT")).toBeInTheDocument();
    expect(screen.getByText("divisions.agent_key_none")).toBeInTheDocument();

    fireEvent.click(
      screen.getAllByRole("button", { name: "event_detail.rotate_key_action" })[0] as Element,
    );
    expect(screen.getByRole("dialog")).toHaveTextContent("divisions.rotate_both");
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_confirm" }));
    await waitFor(() => expect(screen.getAllByText("NEW-AGENT")).toHaveLength(2));
    expect(screen.queryByText("AGENT")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_copy" }));
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("NEW-LOGIN"));
    const copyAgentKey = screen
      .getAllByRole("button", { name: "divisions.agent_key_copy" })
      .at(-1) as Element;
    fireEvent.click(copyAgentKey);
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("NEW-AGENT"));
  });

  it("should show a safe error when key rotation fails", async () => {
    mocks.rotateTeamLoginKey.mockRejectedValue(new Error("rotation failed"));
    render(
      <EventTeamsPanel
        apiClient={{} as never}
        canMutateTenant
        detail={
          {
            ...detail([{ teamId: "team-1", internalSlug: "team-a" }]),
            eventId: "event-1",
          } as EventDetail
        }
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_action" }));
    fireEvent.click(screen.getByRole("button", { name: "event_detail.rotate_key_confirm" }));
    expect(await screen.findByText("rotation failed")).toBeInTheDocument();
  });
});
