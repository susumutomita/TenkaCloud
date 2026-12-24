/**
 * The organizer console of a service that several organizations share: people sign in with their
 * organization's identity provider, and a cookie that no script can read holds the session.
 */
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../src/App";
import type { AppConfig } from "../src/config";
import { I18nProvider } from "../src/i18n";

const origin = window.location.origin;
const PORTAL = "https://play.example.com";
const config: AppConfig = {
  cognitoDomain: `${origin}/api/host`,
  cognitoClientId: "local-host",
  redirectUri: `${origin}/callback`,
  scope: "",
  tenantId: "local-host",
  tenantName: "TenkaCloud",
  apiBaseUrl: `${origin}/api`,
  samlIdpDirectory: {},
  participantPortalUrl: PORTAL,
  features: {
    samlSso: false,
    nonAwsRuntime: false,
    redTeam: false,
    challengePrerequisiteGate: false,
  },
  mode: "local-host",
  organizations: { keys: false },
};

const EVENT_ID = "01HZX0K3M3K9ZQHB3MRQHBA1B2";
const at = "2026-12-24T09:00:00.000Z";
const later = "2099-01-01T00:00:00.000Z";
const owner = {
  memberId: "0".repeat(32),
  label: "First owner",
  role: "Admin",
  enabled: true,
  teams: [],
  createdAt: at,
  signedInAt: at,
};
const player = {
  memberId: "1".repeat(32),
  enabled: true,
  teams: [{ eventId: EVENT_ID, teamId: "t1", teamName: "Alpha" }],
  createdAt: at,
  signedInAt: at,
};
const event = {
  eventId: EVENT_ID,
  name: "Company Cup",
  status: "READY",
  teamCount: 2,
  problemCount: 1,
  createdAt: at,
  updatedAt: at,
  expiresAt: 0,
  teams: [
    { teamId: "t1", internalSlug: "team-alpha", displayName: "Alpha" },
    { teamId: "t2", internalSlug: "team-beta", displayName: "Beta" },
  ],
  problems: [{ problemId: "sqli-demo", defaultRegion: "local" }],
  deploymentsByProblem: {},
  deploymentStatsByProblem: {},
  leaderboard: [],
};

type Answer = (init: RequestInit | undefined) => unknown;

/** Answers what the service does. The key is the method and the path. */
function serve(role: string, answers: Readonly<Record<string, Answer>> = {}) {
  const known: Record<string, Answer> = {
    "GET /api/host/me": () => ({
      user: null,
      role,
      authMethod: "oidc",
      memberId: owner.memberId,
      organization: "acme",
      teamKeys: false,
    }),
    "GET /api/events": () => ({ items: [] }),
    [`GET /api/events/${EVENT_ID}`]: () => event,
    "GET /api/host/catalog": () => ({ items: [] }),
    "GET /api/feature-flags": () => ({ flags: {} }),
    "GET /api/members": () => ({ items: [owner, player] }),
    "GET /api/invitations": () => ({ items: [] }),
    "POST /api/host/sign-out": () => ({ revoked: true }),
    ...answers,
  };
  const network = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const { pathname } = new URL(String(input), origin);
    const answer = known[`${init?.method ?? "GET"} ${pathname}`];
    if (!answer) return Response.json({ message: `unexpected ${pathname}` }, { status: 404 });
    const body = answer(init);
    return body instanceof Response ? body : Response.json(body);
  });
  vi.stubGlobal("fetch", network);
  return network;
}

function open(path: string) {
  return render(
    <I18nProvider>
      <MemoryRouter initialEntries={[path]}>
        <App config={config} />
      </MemoryRouter>
    </I18nProvider>,
  );
}

const sent = (network: ReturnType<typeof serve>, method: string, path: string) =>
  network.mock.calls
    .filter(
      ([input, init]) =>
        (init?.method ?? "GET") === method && new URL(String(input), origin).pathname === path,
    )
    .map(([, init]) => (init?.body ? JSON.parse(String(init.body)) : undefined));

beforeEach(() => {
  window.localStorage.setItem("tenkacloud.application-admin.locale", "en");
  sessionStorage.clear();
});
afterEach(() => {
  window.history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("signing in with one's organization", () => {
  it("asks for the organization and offers no key where keys open nothing", async () => {
    serve("Admin", { "GET /api/host/me": () => Response.json({}, { status: 401 }) });
    open("/events");
    expect(await screen.findByLabelText("Invitation or organization name")).toBeInTheDocument();
    expect(screen.queryByLabelText("Organizer key")).toBeNull();
  });

  it("takes a followed invitation out of the address", async () => {
    window.history.replaceState(null, "", "/login#invite=tcin1.acme-code");
    serve("Admin", { "GET /api/host/me": () => Response.json({}, { status: 401 }) });
    open("/login");
    expect(await screen.findByLabelText("Invitation or organization name")).toHaveValue(
      "tcin1.acme-code",
    );
    expect(window.location.hash).toBe("");
  });

  it("goes on with the cookie of an earlier page, and neither sends nor keeps a token", async () => {
    const network = serve("Admin");
    const kept = vi.spyOn(window.sessionStorage, "setItem");
    open("/members");
    expect(await screen.findByText("First owner")).toBeInTheDocument();
    for (const [, init] of network.mock.calls)
      expect(new Headers(init?.headers).has("authorization")).toBe(false);
    expect(kept).not.toHaveBeenCalled();
  });
});

describe("members", () => {
  it("changes a role and withdraws the access of one person", async () => {
    const network = serve("Admin", {
      [`PATCH /api/members/${owner.memberId}`]: () => ({ ...owner, role: "Viewer" }),
      [`DELETE /api/members/${player.memberId}`]: () => ({
        ...player,
        enabled: false,
        cloudAccessUntil: later,
      }),
    });
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
    open("/members");
    const row = (await screen.findByText(player.memberId)).closest("tr") as HTMLElement;
    expect(within(row).getByText("Alpha")).toBeInTheDocument();
    await userEvent.click(within(row).getByRole("button", { name: "Withdraw access" }));
    expect(confirm).toHaveBeenCalledOnce();
    expect(await screen.findByText("Cloud access goes on for a while")).toBeInTheDocument();
    expect(sent(network, "DELETE", `/api/members/${player.memberId}`)).toHaveLength(1);

    expect(within(row).queryByText("You")).toBeNull();
    expect(screen.getByText("You")).toBeInTheDocument();
    const other = screen.getByText("First owner").closest("tr") as HTMLElement;
    await userEvent.click(within(other).getByRole("button", { name: /Role/u }));
    await userEvent.click(await screen.findByRole("option", { name: /Viewer/u }));
    await waitFor(() =>
      expect(sent(network, "PATCH", `/api/members/${owner.memberId}`)).toEqual([
        { role: "Viewer" },
      ]),
    );
  });

  it("shows who has no access any more, without a way to withdraw it again", async () => {
    const gone = {
      ...player,
      enabled: false,
      teams: [{ eventId: EVENT_ID, teamId: "t1" }],
    };
    serve("Admin", {
      "GET /api/members": () => ({ items: [owner, gone] }),
      [`DELETE /api/members/${owner.memberId}`]: () => ({ ...owner, enabled: false }),
    });
    vi.spyOn(window, "confirm").mockReturnValue(true);
    open("/members");
    const row = (await screen.findByText(player.memberId)).closest("tr") as HTMLElement;
    expect(within(row).getByText("t1")).toBeInTheDocument();
    expect(within(row).getByText("No access")).toBeInTheDocument();
    expect(within(row).queryByRole("button", { name: "Withdraw access" })).toBeNull();
    // Nobody's access to a cloud goes on where the service says nothing of it.
    await userEvent.click(screen.getByRole("button", { name: "Withdraw access" }));
    expect(screen.queryByText("Cloud access goes on for a while")).toBeNull();
  });

  it("shows why the service refused a change", async () => {
    serve("Admin", {
      [`DELETE /api/members/${player.memberId}`]: () =>
        Response.json({ error: "last_owner", message: "Somebody must own it." }, { status: 409 }),
    });
    vi.spyOn(window, "confirm").mockReturnValue(true);
    open("/members");
    const row = (await screen.findByText(player.memberId)).closest("tr") as HTMLElement;
    await userEvent.click(within(row).getByRole("button", { name: "Withdraw access" }));
    expect(await screen.findByText(/Somebody must own it/u)).toBeInTheDocument();
  });

  it("invites an organizer with a link that is shown once", async () => {
    const invitation = {
      invitationId: "i1",
      role: "Viewer",
      status: "open",
      createdAt: at,
      expiresAt: later,
    };
    const copied = vi.fn().mockResolvedValue(undefined);
    const network = serve("Admin", {
      "GET /api/invitations": () => ({ items: [invitation] }),
      "POST /api/invitations": () => ({ items: [{ ...invitation, code: "tcin1.acme-code" }] }),
      "DELETE /api/invitations/i1": () => ({ ...invitation, status: "revoked" }),
    });
    const user = userEvent.setup();
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: copied },
    });
    open("/members");
    await user.click(await screen.findByRole("tab", { name: "Invitations" }));
    await user.click(await screen.findByRole("button", { name: "Create invitation" }));
    await user.click(await screen.findByRole("button", { name: "Copy link" }));
    expect(copied).toHaveBeenCalledWith(`${origin}/login#invite=tcin1.acme-code`);
    expect(sent(network, "POST", "/api/invitations")).toEqual([{ role: "Viewer", hours: 72 }]);
    await user.click(await screen.findByRole("button", { name: "Withdraw invitation" }));
    await waitFor(() => expect(sent(network, "DELETE", "/api/invitations/i1")).toHaveLength(1));
  });

  it("lists who was invited to what, and invites an organizer under a name", async () => {
    const item = (id: string, status: string, rest: object) => ({
      invitationId: id,
      status,
      createdAt: at,
      expiresAt: later,
      ...rest,
    });
    const network = serve("Admin", {
      "GET /api/invitations": () => ({
        items: [
          item("i1", "used", { role: "Operator", label: "Sato" }),
          item("i2", "revoked", { eventId: EVENT_ID, teamId: "t1", teamName: "Alpha" }),
          item("i3", "expired", { eventId: EVENT_ID, teamId: "t2" }),
        ],
      }),
      "POST /api/invitations": () =>
        Response.json({ error: "invitations_full", message: "Too many." }, { status: 409 }),
    });
    open("/members");
    await userEvent.click(await screen.findByRole("tab", { name: "Invitations" }));
    expect(await screen.findByText("Sato")).toBeInTheDocument();
    expect(screen.getByText("Alpha")).toBeInTheDocument();
    expect(screen.getByText("t2")).toBeInTheDocument();
    // Nothing is left to withdraw.
    expect(screen.queryByRole("button", { name: "Withdraw invitation" })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: /Role/u }));
    await userEvent.click(await screen.findByRole("option", { name: /Owner/u }));
    await userEvent.type(screen.getByLabelText(/^Label/u), " Suzuki ");
    await userEvent.click(screen.getByRole("button", { name: "Create invitation" }));
    expect(await screen.findByText(/Too many/u)).toBeInTheDocument();
    expect(sent(network, "POST", "/api/invitations")).toEqual([
      { role: "Admin", hours: 72, label: "Suzuki" },
    ]);
  });

  it("names a member, and asks before it withdraws access", async () => {
    const network = serve("Admin", {
      [`PATCH /api/members/${player.memberId}`]: () => ({ ...player, label: "Suzuki" }),
    });
    vi.spyOn(window, "confirm").mockReturnValue(false);
    open("/members");
    const row = (await screen.findByText(player.memberId)).closest("tr") as HTMLElement;
    await userEvent.click(within(row).getByRole("button", { name: "Withdraw access" }));
    expect(sent(network, "DELETE", `/api/members/${player.memberId}`)).toHaveLength(0);
    await userEvent.click(within(row).getByText(player.memberId));
    await userEvent.type(await screen.findByRole("textbox", { name: /^Label/u }), "Suzuki{Enter}");
    await waitFor(() =>
      expect(sent(network, "PATCH", `/api/members/${player.memberId}`)).toEqual([
        { label: "Suzuki" },
      ]),
    );
  });

  it("registers an identity provider with its secret", async () => {
    const network = serve("Admin", {
      "GET /api/identity-provider": () => ({ configured: false }),
      "PUT /api/identity-provider": () =>
        Response.json({ message: "The provider did not answer." }, { status: 502 }),
    });
    open("/members");
    await userEvent.click(await screen.findByRole("tab", { name: "Sign-in" }));
    const save = await screen.findByRole("button", { name: "Save" });
    expect(save).toBeDisabled();
    await userEvent.type(screen.getByLabelText("Issuer"), "https://login.acme.example");
    await userEvent.type(screen.getByLabelText("Client ID"), "tenkacloud");
    await userEvent.type(screen.getByLabelText("Client secret"), "hidden");
    await userEvent.click(screen.getByRole("checkbox"));
    await userEvent.click(save);
    expect(await screen.findByText(/did not answer/u)).toBeInTheDocument();
    expect(sent(network, "PUT", "/api/identity-provider")).toEqual([
      {
        issuer: "https://login.acme.example",
        clientId: "tenkacloud",
        participants: false,
        clientSecret: "hidden",
      },
    ]);
  });

  it("says why it cannot show the provider or the history", async () => {
    const refused = () => Response.json({ message: "Not now." }, { status: 503 });
    serve("Admin", { "GET /api/identity-provider": refused, "GET /api/history": refused });
    open("/members");
    await userEvent.click(await screen.findByRole("tab", { name: "Sign-in" }));
    expect(await screen.findByText(/Not now/u)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("tab", { name: "History" }));
    expect(await screen.findByText(/Not now/u)).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "History" })).toHaveAttribute("aria-selected", "true");
  });

  it.each([
    ["signs out here and at the service", 200, "/login"],
    ["says so when the service may still know the cookie", 503, "/login?sign-in=sign_out_failed"],
  ])("%s", async (_, status, next) => {
    const network = serve("Admin", {
      "POST /api/host/sign-out": () => Response.json({}, { status }),
    });
    const assign = vi.fn();
    vi.stubGlobal("location", { origin, href: `${origin}/members`, hash: "", search: "", assign });
    open("/members");
    await userEvent.click(await screen.findByRole("button", { name: /acme/u }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Sign out" }));
    await waitFor(() => expect(assign).toHaveBeenCalledWith(next));
    expect(sent(network, "POST", "/api/host/sign-out")).toHaveLength(1);
  });

  it("saves the identity provider and never shows its secret", async () => {
    const known = {
      configured: true,
      issuer: "https://login.acme.example",
      clientId: "tenkacloud",
      hasClientSecret: true,
      participants: false,
      inForce: false,
    };
    const network = serve("Admin", {
      "GET /api/identity-provider": () => known,
      "PUT /api/identity-provider": () => known,
    });
    open("/members");
    await userEvent.click(await screen.findByRole("tab", { name: "Sign-in" }));
    expect(await screen.findByDisplayValue("https://login.acme.example")).toBeInTheDocument();
    expect(screen.getByText(`${PORTAL}/auth/callback`)).toBeInTheDocument();
    expect(screen.getByLabelText("Client secret")).toHaveValue("");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(sent(network, "PUT", "/api/identity-provider")).toEqual([
        {
          issuer: "https://login.acme.example",
          clientId: "tenkacloud",
          participants: false,
        },
      ]),
    );
  });

  it("reads the history page by page", async () => {
    const network = serve("Admin", {
      "GET /api/history": () => ({
        items: [{ at, actor: "operator", action: "member.joined", target: "i1 Admin" }],
        ...(sent(network, "GET", "/api/history").length < 2 ? { before: 7 } : {}),
      }),
    });
    open("/members");
    await userEvent.click(await screen.findByRole("tab", { name: "History" }));
    await userEvent.click(await screen.findByRole("button", { name: "Show earlier" }));
    expect(await screen.findAllByText("member.joined")).toHaveLength(2);
    expect(network.mock.calls.some(([input]) => String(input).endsWith("history?before=7"))).toBe(
      true,
    );
    expect(screen.queryByRole("button", { name: "Show earlier" })).toBeNull();
  });

  it("is for owners only", async () => {
    const network = serve("Operator");
    open("/members");
    expect(await screen.findByText(/Only owners/u)).toBeInTheDocument();
    expect(sent(network, "GET", "/api/members")).toHaveLength(0);
  });
});

describe("an event whose participants sign in one by one", () => {
  it("invites people into teams instead of handing out keys", async () => {
    const network = serve("Operator", {
      "POST /api/invitations": () => ({
        items: ["t1", "t2"].map((teamId) => ({
          invitationId: teamId,
          eventId: EVENT_ID,
          teamId,
          teamName: teamId === "t1" ? "Alpha" : "Beta",
          status: "open",
          createdAt: at,
          expiresAt: later,
          code: `tcin1.acme-${teamId}`,
        })),
      }),
    });
    open(`/events/${EVENT_ID}`);
    await userEvent.click(await screen.findByRole("tab", { name: /^Teams/u }));
    expect(await screen.findByText("Participants (1)")).toBeInTheDocument();
    expect(screen.queryByText("Login key")).toBeNull();
    const perTeam = screen.getByLabelText("Invitations per team");
    fireEvent.change(perTeam, { target: { value: "51" } });
    expect(screen.getByRole("button", { name: "Create invitations" })).toBeDisabled();
    fireEvent.change(perTeam, { target: { value: "2" } });
    await userEvent.click(screen.getByRole("button", { name: "Create invitations" }));
    expect(await screen.findAllByRole("button", { name: "Copy link" })).toHaveLength(2);
    expect(sent(network, "POST", "/api/invitations")).toEqual([
      { eventId: EVENT_ID, perTeam: 2, hours: 72 },
    ]);
  });

  it("invites into chosen teams, and shows out who plays in one of them", async () => {
    const network = serve("Operator", {
      "POST /api/invitations": () => ({ items: [] }),
      [`DELETE /api/members/${player.memberId}`]: () => ({ ...player, enabled: false }),
    });
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValue(true);
    open(`/events/${EVENT_ID}`);
    await userEvent.click(await screen.findByRole("tab", { name: /^Teams/u }));
    const remove = await screen.findByRole("button", { name: "Withdraw access" });
    await userEvent.click(remove);
    expect(sent(network, "DELETE", `/api/members/${player.memberId}`)).toHaveLength(0);
    await userEvent.click(remove);
    await waitFor(() =>
      expect(sent(network, "DELETE", `/api/members/${player.memberId}`)).toHaveLength(1),
    );
    expect(confirm).toHaveBeenCalledTimes(2);
    await userEvent.click(screen.getByRole("button", { name: /All teams/u }));
    await userEvent.click(await screen.findByRole("option", { name: "Beta" }));
    await userEvent.type(screen.getByLabelText(/^Label/u), "Night shift");
    await userEvent.click(screen.getByRole("button", { name: "Create invitations" }));
    await waitFor(() =>
      expect(sent(network, "POST", "/api/invitations")).toEqual([
        { eventId: EVENT_ID, perTeam: 1, hours: 72, teamIds: ["t2"], label: "Night shift" },
      ]),
    );
  });

  it("counts what is still open, and calls what has no name by what identifies it", async () => {
    const pending = { invitationId: "i1", eventId: EVENT_ID, teamId: "t2", status: "open" };
    const times = { createdAt: at, expiresAt: later };
    serve("Operator", {
      "GET /api/members": () => ({
        items: [{ ...player, teams: [{ eventId: EVENT_ID, teamId: "t2" }] }],
      }),
      "GET /api/invitations": () => ({
        items: [
          { ...pending, ...times },
          { ...pending, ...times, invitationId: "i2", status: "used" },
          { ...pending, ...times, invitationId: "i3", eventId: "another" },
        ],
      }),
      [`GET /api/events/${EVENT_ID}`]: () => ({
        ...event,
        teams: [{ teamId: "t2", internalSlug: "team-beta" }],
      }),
      "POST /api/invitations": () =>
        Response.json({ message: "The service is busy." }, { status: 503 }),
    });
    open(`/events/${EVENT_ID}`);
    await userEvent.click(await screen.findByRole("tab", { name: /^Teams/u }));
    expect(await screen.findByText("Open invitations: 1")).toBeInTheDocument();
    expect(screen.getByText("t2")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /All teams/u }));
    await userEvent.click(await screen.findByRole("option", { name: "team-beta" }));
    await userEvent.click(screen.getByRole("button", { name: "Create invitations" }));
    expect(await screen.findByText(/The service is busy/u)).toBeInTheDocument();
  });

  it("shows a viewer who plays, and lets them change nothing", async () => {
    const network = serve("Viewer");
    open(`/events/${EVENT_ID}`);
    await userEvent.click(await screen.findByRole("tab", { name: /^Teams/u }));
    expect(await screen.findByText(/^Participants/u)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Create invitations" })).toBeNull();
    expect(sent(network, "GET", "/api/members")).toHaveLength(0);
  });
});
