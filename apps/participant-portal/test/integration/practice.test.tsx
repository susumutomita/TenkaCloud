/** Somebody without a key or an invitation plays alone, where the service offers that. */
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AuthProvider, useAuth } from "../../src/auth/AuthProvider";
import { AppConfigProvider } from "../../src/config-context";
import { I18nProvider } from "../../src/i18n";
import { localCompetitionConfig } from "../../src/local-host/config";
import { LoginPage } from "../../src/pages/Login";

const origin = window.location.origin;
const runtime = {
  mode: "local-host",
  role: "participant",
  apiBaseUrl: `${origin}/api`,
  organizations: true,
  keys: false,
};
const PLAY = "Play now";
const KEY = "tcteam.practice.first";
const TOKEN = "session-of-the-seat";

function serve(seat: () => Response) {
  const answers: Record<string, () => Response> = {
    "POST /portal/practice": seat,
    "POST /portal/session": () =>
      Response.json({ token: TOKEN, expiresAt: Date.now() + 30 * 60_000 }),
    "GET /portal/me": () =>
      Response.json({
        team: {
          eventId: "E1",
          eventName: "Practice",
          eventStatus: "RUNNING",
          teamId: "t1",
          teamName: "player",
          teamNameSetByCompetitor: true,
        },
        problems: [],
      }),
  };
  const network = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const { pathname } = new URL(String(input));
    const answer = answers[`${init?.method ?? "GET"} ${pathname.slice("/api".length)}`];
    return answer?.() ?? Response.json({ error: "unauthorized" }, { status: 401 });
  });
  vi.stubGlobal("fetch", network);
  return network;
}

function Arena() {
  return <p>playing for {useAuth().session?.teamName ?? "nobody"}</p>;
}

function open(practiceMinutes?: number) {
  const config = localCompetitionConfig({ ...runtime, practiceMinutes }, origin);
  return render(
    <I18nProvider>
      <AppConfigProvider config={config}>
        <MemoryRouter initialEntries={["/login"]}>
          <AuthProvider config={config}>
            <Routes>
              <Route path="/login" element={<LoginPage config={config} />} />
              <Route path="/" element={<Arena />} />
            </Routes>
          </AuthProvider>
        </MemoryRouter>
      </AppConfigProvider>
    </I18nProvider>,
  );
}

beforeEach(() => {
  localStorage.setItem("tenkacloud.portal.locale", "en");
});
afterEach(() => {
  window.history.replaceState(null, "", "/");
  localStorage.clear();
  vi.unstubAllGlobals();
});

describe("practice for anybody", () => {
  it("is not offered where the service does not name it", async () => {
    serve(() => Response.error());
    open();
    expect(await screen.findByLabelText("Invitation or organization name")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: PLAY })).toBeNull();
  });

  it("goes on into a seat of one's own, even where keys open no organization", async () => {
    const network = serve(() => Response.json({ teamLoginKey: KEY, minutes: 30 }, { status: 201 }));
    open(30);
    expect(await screen.findByText(/30 minutes/u)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: PLAY }));
    expect(await screen.findByText("playing for player")).toBeInTheDocument();
    const sent = network.mock.calls.map(([input, init]) => ({
      path: new URL(String(input)).pathname,
      authorization: new Headers(init?.headers).get("authorization"),
    }));
    expect(sent).toContainEqual({ path: "/api/portal/practice", authorization: null });
    expect(sent).toContainEqual({ path: "/api/portal/session", authorization: `Bearer ${KEY}` });
    expect(sent).toContainEqual({ path: "/api/portal/me", authorization: `Bearer ${TOKEN}` });
  });

  it.each([
    [503, /Every seat is taken/u],
    [429, /in one minute/u],
    [500, /could not/u],
  ])("says what to do when the service answers %i, and can be asked again", async (status, why) => {
    serve(() => Response.json({ error: "refused", message: "internal" }, { status }));
    open(30);
    const play = await screen.findByRole("button", { name: PLAY });
    fireEvent.click(play);
    expect(await screen.findByRole("alert")).toHaveTextContent(why);
    await waitFor(() => expect(screen.getByRole("button", { name: PLAY })).toBeEnabled());
  });

  it("gives way to an invitation", async () => {
    window.history.replaceState(null, "", "/login#invite=tcin1.acme-next");
    serve(() => Response.error());
    open(30);
    expect(await screen.findByLabelText("Invitation or organization name")).toHaveValue(
      "tcin1.acme-next",
    );
    expect(screen.queryByRole("button", { name: PLAY })).toBeNull();
  });
});
