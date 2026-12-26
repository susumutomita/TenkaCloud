/**
 * The portal of a service that several organizations share: participants sign in with their
 * organization's identity provider, and a cookie that no script can read holds the session.
 */
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AuthProvider, useAuth } from "../../src/auth/AuthProvider";
import type { AppConfig } from "../../src/config";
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
};
const config = localCompetitionConfig({ ...runtime, keys: false }, origin);

const alpha = {
  eventId: "E1",
  eventName: "Winter Cup",
  eventStatus: "RUNNING",
  teamId: "t1",
  teamName: "Alpha",
};
const beta = { ...alpha, eventId: "E2", eventName: "Spring Cup", teamId: "t2", teamName: "Beta" };
const FIELD = "Invitation or organization name";

interface Served {
  readonly teams?: readonly (typeof alpha)[];
  readonly teamId?: string;
  readonly signedIn?: boolean;
  readonly signOut?: number;
}

/** Answers what the service does, and remembers which team was chosen. */
function serve({ teams = [alpha], teamId, signedIn = true, signOut = 200 }: Served = {}) {
  let chosen = teamId;
  const session = () => ({
    memberId: "m1",
    expiresAt: Date.now() + 60 * 60_000,
    teams,
    ...(chosen ? { teamId: chosen } : {}),
  });
  const choose = (body: unknown) => {
    chosen = (JSON.parse(String(body)) as { teamId: string }).teamId;
    return { teamId: chosen };
  };
  const view = () => {
    const team = teams.find((it) => it.teamId === chosen);
    return team && { team: { ...team, teamNameSetByCompetitor: true }, problems: [] };
  };
  const open: Record<string, () => Response> = {
    "POST /portal/sign-out": () => Response.json({}, { status: signOut }),
    "POST /portal/me/public-web/logout": () => Response.json({}),
  };
  const guarded: Record<string, (body: unknown) => object | undefined> = {
    "GET /portal/session": session,
    "POST /portal/session/team": choose,
    "GET /portal/me": view,
  };
  const network = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const { pathname } = new URL(String(input));
    const call = `${init?.method ?? "GET"} ${pathname.slice("/api".length)}`;
    const answer = open[call];
    if (answer) return answer();
    if (!signedIn) return Response.json({ error: "unauthorized" }, { status: 401 });
    const body = guarded[call]?.(init?.body);
    return Response.json(body ?? {}, { status: body ? 200 : 409 });
  });
  vi.stubGlobal("fetch", network);
  return network;
}

const calls = (network: ReturnType<typeof serve>) =>
  network.mock.calls.map(
    ([input, init]) => `${init?.method ?? "GET"} ${new URL(String(input)).pathname.slice(4)}`,
  );

function Arena() {
  const auth = useAuth();
  return (
    <>
      <p>playing for {auth.session?.teamName ?? "nobody"}</p>
      <button type="button" onClick={() => auth.logout()}>
        leave
      </button>
      {auth.leaveTeam && (
        <button type="button" onClick={auth.leaveTeam}>
          switch
        </button>
      )}
    </>
  );
}

function open(path = "/login", used: AppConfig = config) {
  return render(
    <I18nProvider>
      <AppConfigProvider config={used}>
        <MemoryRouter initialEntries={[path]}>
          <AuthProvider config={used}>
            <Routes>
              <Route path="/login" element={<LoginPage config={used} />} />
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
  vi.restoreAllMocks();
});

describe("a portal where people sign in with their organization", () => {
  it("asks for the organization, and for a key only where keys open something", async () => {
    serve({ signedIn: false });
    const only = open();
    expect(await screen.findByLabelText(FIELD)).toBeInTheDocument();
    expect(document.querySelectorAll("form")).toHaveLength(1);
    only.unmount();
    open("/login", localCompetitionConfig({ ...runtime, keys: true }, origin));
    expect(await screen.findByLabelText(FIELD)).toBeInTheDocument();
    expect(document.querySelectorAll("form")).toHaveLength(2);
  });

  it("is an ordinary portal where the host names no organizations", () => {
    const local = localCompetitionConfig({ ...runtime, organizations: undefined }, origin);
    expect(local.organizations).toBeUndefined();
  });

  it("goes on for the only team, without a token to send or to keep", async () => {
    const network = serve();
    open();
    expect(await screen.findByText("playing for Alpha")).toBeInTheDocument();
    expect(calls(network)).toEqual([
      "GET /portal/session",
      "POST /portal/session/team",
      "GET /portal/me",
    ]);
    for (const [, init] of network.mock.calls)
      expect(new Headers(init?.headers).has("authorization")).toBe(false);
    expect(Object.keys({ ...localStorage })).toEqual(["tenkacloud.portal.locale"]);
  });

  it("lets somebody with several events choose, and choose again", async () => {
    serve({ teams: [alpha, beta] });
    open();
    fireEvent.click(await screen.findByRole("button", { name: /Spring Cup/u }));
    expect(await screen.findByText("playing for Beta")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "switch" }));
    expect(screen.getByText("playing for nobody")).toBeInTheDocument();
  });

  it("says why a team could not be entered, and offers the choice again", async () => {
    const network = serve({ teams: [alpha, beta] });
    open();
    const choice = await screen.findByRole("button", { name: /Spring Cup/u });
    network.mockImplementationOnce(async () =>
      Response.json({ error: "team_gone", message: "This team is gone." }, { status: 404 }),
    );
    fireEvent.click(choice);
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(choice).toBeEnabled();
  });

  it("asks again when the team of a sign-in cannot be read", async () => {
    const network = serve({ teams: [alpha, beta], teamId: "gone" });
    const answers = network.getMockImplementation();
    network.mockImplementation(async (input, init) =>
      String(input).endsWith("/portal/me")
        ? Response.json({ error: "unavailable" }, { status: 503 })
        : (answers?.(input, init) ?? Response.error()),
    );
    const warned = vi.spyOn(console, "warn").mockReturnValue(undefined);
    open();
    expect(await screen.findByRole("button", { name: /Spring Cup/u })).toBeInTheDocument();
    expect(warned).toHaveBeenCalledWith("The team of this sign-in could not be read.");
  });

  it("goes on for the team chosen before", async () => {
    serve({ teams: [alpha, beta], teamId: "t2" });
    open("/login");
    expect(await screen.findByText("playing for Beta")).toBeInTheDocument();
  });

  it("asks somebody without a team for an invitation", async () => {
    serve({ teams: [] });
    open();
    expect(await screen.findByText(/You are in no team yet/u)).toBeInTheDocument();
    expect(screen.getByLabelText(FIELD)).toBeInTheDocument();
  });

  it("offers a further invitation to somebody who is signed in already", async () => {
    window.history.replaceState(null, "", "/login#invite=tcin1.acme-next");
    serve();
    open();
    expect(await screen.findByLabelText(FIELD)).toHaveValue("tcin1.acme-next");
    expect(window.location.hash).toBe("");
  });

  it("ends the cookie's session last, because it proves whose access ends", async () => {
    const network = serve();
    open();
    await screen.findByText("playing for Alpha");
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "leave" })));
    await waitFor(() =>
      expect(calls(network).slice(-2)).toEqual([
        "POST /portal/me/public-web/logout",
        "POST /portal/sign-out",
      ]),
    );
    expect(screen.getByText("playing for nobody")).toBeInTheDocument();
  });

  it("says so when it is not sure that the access ended", async () => {
    const network = serve({ signOut: 503 });
    const answers = network.getMockImplementation();
    network.mockImplementation(async (input, init) =>
      String(input).endsWith("/public-web/logout")
        ? Response.json({}, { status: 503 })
        : (answers?.(input, init) ?? Response.error()),
    );
    const warned = vi.spyOn(console, "warn").mockReturnValue(undefined);
    const assign = vi.fn();
    vi.stubGlobal("location", { origin, href: `${origin}/login`, hash: "", search: "", assign });
    open();
    await screen.findByText("playing for Alpha");
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "leave" })));
    await waitFor(() => expect(assign).toHaveBeenCalledWith("/login?sign-in=sign_out_failed"));
    expect(warned).toHaveBeenCalledWith("Public Web access revocation could not be confirmed.");
    expect(calls(network).at(-1)).toBe("POST /portal/sign-out");
  });

  it("says so when the service cannot be read, instead of guessing", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("offline")));
    const warned = vi.spyOn(console, "warn").mockReturnValue(undefined);
    open();
    expect(await screen.findByLabelText(FIELD)).toBeInTheDocument();
    expect(warned).toHaveBeenCalledWith("The sign-in of this browser could not be read.");
  });
});
