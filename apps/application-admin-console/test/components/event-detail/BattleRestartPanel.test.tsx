import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../../../src/api/client";
import type { EventDetail } from "../../../src/api/events-client";
import { BattleRestartPanel } from "../../../src/components/event-detail/BattleRestartPanel";

vi.mock("../../../src/data/problems", () => ({
  findProblem: (id: string) => (id === "duel" ? { coordination: true } : {}),
}));

const t = (key: string) => key;
const post = vi.fn();
const onRestarted = vi.fn();
const detail = (over: Partial<EventDetail> = {}): EventDetail =>
  ({
    eventId: "EV1",
    status: "READY",
    problems: [{ problemId: "alpha" }, { problemId: "duel" }],
    deploymentsByProblem: { alpha: [{ status: "COMPLETE" }], duel: [{ status: "COMPLETE" }] },
    ...over,
  }) as unknown as EventDetail;
const show = (over: Partial<EventDetail> = {}, canMutateTenant = true) =>
  render(
    <BattleRestartPanel
      apiClient={{ post } as unknown as ApiClient}
      canMutateTenant={canMutateTenant}
      detail={detail(over)}
      onRestarted={onRestarted}
      t={t}
    />,
  );
const button = (name: string) => screen.getByRole("button", { name });
const confirm = () => {
  fireEvent.click(button("event_detail.battle_restart"));
  fireEvent.click(button("event_detail.battle_restart_confirm"));
};

beforeEach(() => post.mockResolvedValue({ runId: "r1" }));
afterEach(() => vi.resetAllMocks());

describe("BattleRestartPanel", () => {
  it("starts the Battle over only after it was confirmed", async () => {
    show();
    fireEvent.click(button("event_detail.battle_restart"));
    fireEvent.click(button("event_detail.modal_cancel"));
    expect(post).not.toHaveBeenCalled();
    confirm();
    expect(await screen.findByText("event_detail.battle_restart_done")).toBeInTheDocument();
    expect(post).toHaveBeenCalledExactlyOnceWith("events/EV1/problems/duel/coordination/reset", {});
    expect(onRestarted).toHaveBeenCalledOnce();
  });

  it("says why the match was not started over", async () => {
    post.mockRejectedValue(new Error("event_ended"));
    show();
    confirm();
    expect(await screen.findByText("event_ended")).toBeInTheDocument();
    expect(screen.queryByText("event_detail.battle_restart_done")).not.toBeInTheDocument();
    expect(onRestarted).not.toHaveBeenCalled();
    await waitFor(() => expect(button("event_detail.battle_restart")).toBeEnabled());
  });

  it("cannot be used by someone who may only look", () => {
    show({}, false);
    expect(button("event_detail.battle_restart")).toBeDisabled();
  });

  it.each([
    ["there is no Battle", { problems: [{ problemId: "alpha" }] }],
    ["its environments are not ready", { deploymentsByProblem: { duel: [{ status: "PENDING" }] } }],
    ["nothing was deployed", { deploymentsByProblem: {} }],
    ["the event has ended", { status: "ENDED" }],
    ["its end has passed", { startsAt: "2020-01-01T00:00:00Z", endsAt: "2020-01-01T01:00:00Z" }],
  ])("is not offered when %s", (_reason, over) => {
    const { container } = show(over as unknown as Partial<EventDetail>);
    expect(container).toBeEmptyDOMElement();
  });
});
