import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../src/App";
import type { AppConfig } from "../src/config";
import { I18nProvider } from "../src/i18n";

const config: AppConfig = {
  mode: "demo",
  tenantName: "Shared placeholder", // ← 画面には出さない値
  apiBaseUrl: "https://demo.invalid",
  participantPortalUrl: "/portal-demo",
};
const fetchMock = vi.fn();

function renderApp(initialPath: string | { pathname: string; state: unknown }) {
  // jsdom の navigator.language = "en-US" だと英語になるため ja を明示する。
  localStorage.setItem("tenkacloud.application-admin.locale", "ja");
  return render(
    <I18nProvider>
      <MemoryRouter initialEntries={[initialPath]}>
        <App config={config} />
      </MemoryRouter>
    </I18nProvider>,
  );
}

beforeEach(() => vi.stubGlobal("fetch", fetchMock));
afterEach(() => {
  // The demo has no server.
  expect(fetchMock).not.toHaveBeenCalled();
  localStorage.clear();
  vi.unstubAllGlobals();
});

const home = () => screen.findByRole("heading", { level: 1, name: /demo-operator@.* さん/ });

describe("App in the demo", () => {
  it("opens the home page without a sign-in and shows only what the demo has", async () => {
    renderApp("/");
    expect(await home()).toBeInTheDocument();
    expect(screen.queryByText(/Shared placeholder/)).toBeNull();
    for (const label of ["Events", "クラウド連携", "Problems"])
      expect(screen.getByRole("link", { name: label })).toBeInTheDocument();
    for (const label of ["Deployments", "ユーザー", "設定", "ID プロバイダ", "監査ログ"])
      expect(screen.queryByRole("link", { name: label })).toBeNull();
  });

  it.each(["/deployments/job-1", "/users", "/settings", "/callback?code=x&state=y"])(
    "sends an address that no longer exists to the home page: %s",
    async (path) => {
      renderApp(path);
      expect(await home()).toBeInTheDocument();
    },
  );

  it("opens a deep link once its session is there", async () => {
    renderApp("/events");
    expect(
      await screen.findByRole("heading", { level: 1, name: /Event 一覧/ }),
    ).toBeInTheDocument();
  });

  it("stays in the demo after signing out", async () => {
    const assign = vi.fn();
    vi.stubGlobal("location", { ...window.location, assign });
    renderApp("/events");
    await screen.findByRole("heading", { level: 1, name: /Event 一覧/ });
    fireEvent.click(screen.getByRole("button", { name: /demo-operator@/ }));
    await act(async () => fireEvent.click(await screen.findByText("サインアウト")));
    await waitFor(() => expect(screen.getByRole("link", { name: "Problems" })).toBeInTheDocument());
    expect(assign).not.toHaveBeenCalled();
  });
});
