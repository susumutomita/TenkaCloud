import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { type ConsoleAuthCopy, ConsoleAuthShell } from "../src/ConsoleAuthShell";

/**
 * ConsoleAuthShell (= 主催者画面の sign-in 二段組 shell) の振る舞いを固定する。
 * 検証観点: 装飾 opcard / JA-EN トグルが
 * onLocale を呼ぶ / children (= step area) の描画。
 */
const copy: ConsoleAuthCopy = {
  planeLabel: "Local competition",
  eyebrow: "TENKACLOUD",
  headlineLead: "Run your competition, ",
  headlineEm: "from one console.",
  lede: "Create events, choose problems and manage teams.",
  kicker: "Organizer",
  title: "Organizer sign-in",
  subtitle: "Sign in with the organizer key.",
  footEvent: "Open Arena · Season 01",
};

function renderShell(over: Partial<Parameters<typeof ConsoleAuthShell>[0]> = {}) {
  const onLocale = vi.fn();
  render(
    <ConsoleAuthShell copy={copy} locale="ja" onLocale={onLocale} {...over}>
      <button type="button">step-area</button>
    </ConsoleAuthShell>,
  );
  return { onLocale };
}

describe("ConsoleAuthShell", () => {
  it("should render the copy, the step and the decorative card", () => {
    renderShell();
    expect(screen.getByText("Local competition")).toBeInTheDocument();
    expect(screen.getByText("Organizer sign-in")).toBeInTheDocument();
    expect(screen.getByText("from one console.")).toBeInTheDocument();
    expect(screen.getByText("step-area")).toBeInTheDocument();
    expect(screen.getByText("OPEN ARENA · SEASON 01")).toBeInTheDocument();
    expect(screen.getByText("16 teams")).toBeInTheDocument();
    expect(screen.getByText("COMPLETE")).toBeInTheDocument();
  });

  it("should mark the active locale and call onLocale on toggle", () => {
    const { onLocale } = renderShell();
    expect(screen.getByRole("button", { name: "JA" })).toHaveClass("on");
    fireEvent.click(screen.getByRole("button", { name: "EN" }));
    expect(onLocale).toHaveBeenCalledWith("en");
    fireEvent.click(screen.getByRole("button", { name: "JA" }));
    expect(onLocale).toHaveBeenCalledWith("ja");
  });
});
