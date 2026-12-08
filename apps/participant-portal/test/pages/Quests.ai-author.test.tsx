import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { I18nProvider } from "../../src/i18n";
import { AiProblemAuthor } from "../../src/pages/Quests.ai-author";

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.removeItem("tenkacloud.portal.locale");
});

it("copies the Japanese local-only authoring instructions", async () => {
  localStorage.setItem("tenkacloud.portal.locale", "ja");
  const writeText = vi.fn(async (_text: string) => undefined);
  // Keep the real Navigator, but replace the only API called by the copy control.
  vi.stubGlobal("navigator", Object.create(navigator, { clipboard: { value: { writeText } } }));
  render(
    <I18nProvider>
      <AiProblemAuthor />
    </I18nProvider>,
  );
  expect(screen.getByRole("heading", { name: "AIを使って問題を作る" })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "作問プロンプトをコピー" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
  const [[prompt]] = writeText.mock.calls;
  expect(prompt).toContain("https://github.com/susumutomita/TenkaCloudChallenge");
  expect(prompt).toContain("make agent-gate");
  expect(prompt).toContain("実AWSへのデプロイ、公開、pushは私の明示的な指示があるまで");
});

it("uses the English manual and exposes manually selectable prompt text", () => {
  localStorage.setItem("tenkacloud.portal.locale", "en");
  render(
    <I18nProvider>
      <AiProblemAuthor />
    </I18nProvider>,
  );
  expect(screen.getByRole("link", { name: "Problem author manual" })).toHaveAttribute(
    "href",
    "https://tenkacloud.com/docs/manual/problem-author/index.en.html",
  );
  fireEvent.click(screen.getByRole("button", { name: "View the prompt" }));
  expect(screen.getByText(/Help me author one TenkaCloud exercise/)).toBeVisible();
});
