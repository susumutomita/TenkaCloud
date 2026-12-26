import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  authorizationHeader,
  cookieSession,
  isCookieSession,
  isInvitation,
  OrganizationSignInForm,
  organizationSignInMessages,
  signOutOfOrganization,
} from "../src";

const messages: Readonly<Record<string, string>> = organizationSignInMessages.en;
const t = (key: string) => messages[key.replace("organization_sign_in.", "")] ?? key;
const API = "https://admin.example.com/api";
const INVITATION = "tcin1.acme-Zm9v";
const leave = vi.fn();
const original = window.location;

function openAt(search = "") {
  Object.defineProperty(window, "location", {
    configurable: true,
    value: { search, assign: leave },
  });
}

function show(invitation: string | null = null) {
  return render(
    <OrganizationSignInForm
      apiBaseUrl={API}
      door="host"
      invitation={invitation}
      t={t}
      buttonClassName="sso"
    />,
  );
}

function answer(body: unknown, status = 200) {
  const network = vi.fn(async (_url: string, _init?: RequestInit) =>
    Response.json(body, { status }),
  );
  vi.stubGlobal("fetch", network);
  return network;
}

const field = () => screen.getByLabelText(messages.field ?? "");
const submit = () => fireEvent.submit(document.querySelector("form") as HTMLFormElement);

beforeEach(() => openAt());
afterEach(() => {
  Object.defineProperty(window, "location", { configurable: true, value: original });
  localStorage.clear();
  leave.mockReset();
  vi.unstubAllGlobals();
});

describe("a session that a cookie holds", () => {
  it("says who somebody is and is never sent", () => {
    const token = cookieSession({ "custom:tenantName": "株式会社" });
    expect(token).toMatch(/^cookie\.[\w-]+\.$/u);
    expect(isCookieSession(token)).toBe(true);
    expect(authorizationHeader(token)).toEqual({});
    expect(authorizationHeader("a.b.c")).toEqual({ authorization: "Bearer a.b.c" });
  });
});

describe("OrganizationSignInForm", () => {
  it("names the organization and goes to its provider", async () => {
    const network = answer({ location: "https://login.acme.example/authorize?state=1" });
    show();
    fireEvent.change(field(), { target: { value: " Acme " } });
    submit();
    await waitFor(() =>
      expect(leave).toHaveBeenCalledWith("https://login.acme.example/authorize?state=1"),
    );
    const [url, init] = network.mock.calls[0] ?? [];
    expect(url).toBe(`${API}/host/sign-in`);
    expect(JSON.parse(String(init?.body))).toEqual({ organization: "acme" });
  });

  it("sends a followed invitation, and remembers the organization but not the code", async () => {
    const network = answer({ location: "https://login.acme.example/authorize" });
    const first = show(INVITATION);
    expect(isInvitation(INVITATION)).toBe(true);
    expect(field()).toHaveValue(INVITATION);
    submit();
    await waitFor(() => expect(leave).toHaveBeenCalled());
    expect(JSON.parse(String(network.mock.calls[0]?.[1]?.body))).toEqual({
      invitation: INVITATION,
    });
    expect(Object.values({ ...localStorage })).toEqual(["acme"]);
    first.unmount();
    show();
    expect(field()).toHaveValue("acme");
  });

  it("follows an invitation that is opened on the same page", () => {
    const { rerender } = show();
    rerender(
      <OrganizationSignInForm
        apiBaseUrl={API}
        door="host"
        invitation={INVITATION}
        t={t}
        buttonClassName="sso"
      />,
    );
    expect(field()).toHaveValue(INVITATION);
  });

  it.each([
    [{ kind: "identity_not_configured" }, 404, "identity_not_configured"],
    [{ kind: "something_new" }, 400, "failed"],
    [{}, 429, "too_many"],
    [{ location: "javascript:alert(1)" }, 200, "failed"],
  ] as const)("says why it stayed after %j", async (body, status, reason) => {
    answer(body, status);
    show(INVITATION);
    submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(messages[reason] ?? "");
    expect(leave).not.toHaveBeenCalled();
    expect(screen.getByRole("button")).toBeEnabled();
  });

  it("says so when the service cannot be reached", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("offline")));
    show(INVITATION);
    submit();
    expect(await screen.findByRole("alert")).toHaveTextContent(messages.failed ?? "");
  });

  it("explains the reason that the service put in the address", () => {
    openAt("?sign-in=no_membership");
    show();
    expect(screen.getByRole("alert")).toHaveTextContent(messages.no_membership ?? "");
  });

  it("shows no text that the address brings along", () => {
    openAt("?sign-in=Call%20this%20number");
    show();
    expect(screen.getByRole("alert")).toHaveTextContent(messages.failed ?? "");
  });
});

describe("signOutOfOrganization", () => {
  it("fails where the service did not confirm it", async () => {
    const network = answer({ revoked: true });
    await signOutOfOrganization(API, "portal");
    expect(network.mock.calls[0]?.[0]).toBe(`${API}/portal/sign-out`);
    answer({}, 503);
    await expect(signOutOfOrganization(API, "portal")).rejects.toThrow("503");
  });
});
