import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  DIVISION_INSTRUCTION_MAX_LENGTH,
  type DivisionInstructionView,
  type ParticipantTeamView,
  PortalValidationError,
  type RecoveryVerdict,
  type TeamDivisionView,
} from "../api/portal-client";

/** Issue #3591: 部門・操作できる主体・1 回だけの指示・復旧の判定を、文言は i18n key のまま見る。 */
const { mockSend } = vi.hoisted(() => ({ mockSend: vi.fn() }));
vi.mock("../api/portal-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/portal-client")>()),
  sendDivisionInstruction: mockSend,
}));
vi.mock("../i18n", () => {
  const t = (key: string, params?: Readonly<Record<string, string | number>>) =>
    params ? `${key}|${JSON.stringify(params)}` : key;
  return { useT: () => t, useI18n: () => ({ locale: "ja", t }) };
});

const { DivisionPanel, DivisionReadOnlyNotice } = await import("./DivisionPanel");

const onChanged = vi.fn(async () => undefined);

function division(over: Partial<TeamDivisionView> = {}): TeamDivisionView {
  return {
    division: "ai",
    actor: "human",
    readOnly: true,
    agentModel: "shared-model",
    agentBudget: "5 USD",
    recovery: [],
    ...over,
  };
}

function panel(over: Partial<TeamDivisionView> = {}) {
  const view: ParticipantTeamView = {
    team: { teamName: "Blue", teamNameSetByCompetitor: true },
    problems: [
      {
        jobId: "job-1",
        problemId: "recovery",
        name: "復旧の演習",
        region: "ap-northeast-1",
        awsAccountId: "123456789012",
        status: "COMPLETE",
        stackOutputs: {},
        expiresAt: 0,
        score: 0,
        deployLog: { cursor: "0", entries: [] },
      },
    ],
    division: division(over),
  };
  return (
    <DivisionPanel
      view={view}
      apiBaseUrl="https://api.example.com"
      sessionToken="session"
      onChanged={onChanged}
    />
  );
}

const instructed = (instruction: DivisionInstructionView, over: Partial<TeamDivisionView> = {}) =>
  render(panel({ instruction, ...over }));

const button = (key: string) => screen.getByRole("button", { name: `division.${key}` });

beforeEach(() => {
  mockSend.mockReset();
  onChanged.mockClear();
});

describe("DivisionPanel", () => {
  it.each(["human", "pair", "ai"] as const)("says who operates in the %s division", (name) => {
    render(panel({ division: name, readOnly: false }));
    expect(screen.getByText(`division.rule_${name}`)).toBeInTheDocument();
    // 人間オンリーでは AI を使わないので、AI の条件は出さない。
    const conditions = name === "human" ? 0 : 1;
    expect(screen.queryAllByText("shared-model")).toHaveLength(conditions);
    expect(screen.queryAllByText("5 USD")).toHaveLength(conditions);
    expect(screen.queryAllByText("division.conditions_note")).toHaveLength(conditions);
    expect(screen.queryByText("division.instruction_header")).toBeNull();
  });

  it("shows nothing when the event has no divisions", () => {
    const { container } = render(
      <DivisionPanel
        view={{ team: { teamName: "Blue", teamNameSetByCompetitor: true }, problems: [] }}
        apiBaseUrl=""
        sessionToken=""
        onChanged={onChanged}
      />,
    );
    expect(container.textContent).toBe("");
  });

  it.each<RecoveryVerdict>(["recovered", "unstable", "down", "insufficient", "violation"])(
    "shows the %s verdict with the minutes behind it",
    (verdict) => {
      render(
        panel({
          recovery: [{ problemId: "recovery", verdict, healthyMinutes: 3, requiredMinutes: 5 }],
        }),
      );
      expect(screen.getByText("復旧の演習")).toBeInTheDocument();
      expect(screen.getByText(`division.verdict_${verdict}`)).toBeInTheDocument();
      expect(screen.getByText(`division.detail_${verdict}`)).toBeInTheDocument();
      expect(
        screen.getByText('division.recovery_minutes|{"healthy":3,"required":5}'),
      ).toBeInTheDocument();
    },
  );
});

describe("the AI division's one instruction", () => {
  const write = (text: string) =>
    fireEvent.change(screen.getByRole("textbox"), { target: { value: text } });

  it("sends only after a confirmation, then shows what was sent instead of the form", async () => {
    mockSend.mockResolvedValue(
      division({
        instruction: { open: false, sentAt: "2026-07-27T00:00:00Z", text: "nginx を戻して" },
      }),
    );
    instructed({ open: true });
    expect(button("instruction_send")).toBeDisabled();
    write("  nginx を戻して  ");
    fireEvent.click(button("instruction_send"));
    expect(mockSend).not.toHaveBeenCalled();

    fireEvent.click(button("instruction_confirm_send"));
    expect(await screen.findByText("nginx を戻して")).toBeInTheDocument();
    expect(mockSend).toHaveBeenCalledExactlyOnceWith(
      "https://api.example.com",
      "session",
      "nginx を戻して",
    );
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(onChanged).toHaveBeenCalledOnce();
  });

  it("keeps the draft when the person goes back from the confirmation", () => {
    instructed({ open: true });
    write("下書き");
    fireEvent.click(button("instruction_send"));
    fireEvent.click(button("instruction_cancel"));
    expect(screen.getByRole("textbox")).toHaveValue("下書き");
    expect(mockSend).not.toHaveBeenCalled();
  });

  it("does not offer to send a text the host refuses for its length", () => {
    instructed({ open: true });
    write("x".repeat(DIVISION_INSTRUCTION_MAX_LENGTH + 1));
    expect(button("instruction_send")).toBeDisabled();
    expect(screen.getByText("division.instruction_error_invalid")).toBeInTheDocument();
  });

  it.each([
    [new PortalValidationError("instruction_closed"), "division.instruction_error_closed"],
    [new PortalValidationError("instruction_already_sent"), "division.instruction_error_sent"],
    [new PortalValidationError("invalid_instruction"), "division.instruction_error_invalid"],
    [new PortalValidationError("scoring_locked"), "入力値が不正です。"],
    [new Error("network down"), "network down"],
  ])("explains a refused send and reads the state again: %s", async (error, message) => {
    mockSend.mockRejectedValue(error);
    instructed({ open: true });
    write("指示");
    fireEvent.click(button("instruction_send"));
    fireEvent.click(button("instruction_confirm_send"));
    expect(await screen.findByText(message)).toBeInTheDocument();
    await waitFor(() => expect(onChanged).toHaveBeenCalledOnce());
  });

  it("keeps the reason on screen when the start closed the form", async () => {
    mockSend.mockRejectedValue(new PortalValidationError("instruction_closed"));
    const { rerender } = instructed({ open: true });
    write("指示");
    fireEvent.click(button("instruction_send"));
    fireEvent.click(button("instruction_confirm_send"));
    await screen.findByText("division.instruction_error_closed");
    rerender(panel({ instruction: { open: false } }));
    expect(screen.getByText("division.instruction_error_closed")).toBeInTheDocument();
    expect(screen.getByText("division.instruction_missed")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("does not show the agent a form, or a text it may not read yet", () => {
    const { rerender } = instructed({ open: false }, { actor: "agent" });
    expect(screen.getByText("division.instruction_none")).toBeInTheDocument();
    rerender(
      panel({
        actor: "agent",
        instruction: { open: false, sentAt: "2026-07-27T00:00:00Z" },
      }),
    );
    expect(screen.getByText("division.instruction_hidden")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});

describe("DivisionReadOnlyNotice", () => {
  it("gives the reason for the signed-in key, and nothing while it may operate", () => {
    const { container, rerender } = render(<DivisionReadOnlyNotice division={division()} />);
    expect(screen.getByText("division.read_only_header")).toBeInTheDocument();
    rerender(<DivisionReadOnlyNotice division={division({ actor: "agent" })} />);
    expect(screen.getByText("division.agent_read_only_header")).toBeInTheDocument();
    rerender(<DivisionReadOnlyNotice division={division({ readOnly: false })} />);
    expect(container.textContent).toBe("");
  });
});
