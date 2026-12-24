import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AuthProvider, useAuth } from "../../src/auth/AuthProvider";
import type { AppConfig } from "../../src/config";

const devConfig: AppConfig = {
  apiBaseUrl: "http://localhost:3199/dev-mock",
  eventTitle: "Test Event",
  eventRegion: "ap-northeast-1",
  mode: "dev-mock",
  cloudMode: "mock",
};

const prodConfig: AppConfig = {
  apiBaseUrl: "https://api.example.com/prod",
  eventTitle: "Test Event",
  eventRegion: "ap-northeast-1",
  mode: "backend",
  cloudMode: "real",
};

const LOGIN_KEY = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE";
const SESSION = {
  token: "tcps1.issued-by-the-server",
  expiresAt: Date.now() + 12 * 60 * 60 * 1000,
};
const bearerOf = (init?: RequestInit) => new Headers(init?.headers).get("authorization");

/** The exchange and the team view, answered as the server does. */
function portalNetwork(answer: { expiresAt?: number; team?: object } = {}) {
  const { expiresAt, team } = {
    expiresAt: SESSION.expiresAt,
    team: { teamName: "Alpha", teamNameSetByCompetitor: false, eventId: "EV1", teamId: "T1" },
    ...answer,
  };
  const network = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) =>
    String(input).endsWith("/portal/session")
      ? Response.json({ token: SESSION.token, expiresAt })
      : Response.json({ team, problems: [] }),
  );
  vi.stubGlobal("fetch", network);
  return network;
}

const renderAuth = (config: AppConfig) =>
  renderHook(() => useAuth(), {
    wrapper: ({ children }) => <AuthProvider config={config}>{children}</AuthProvider>,
  });

describe("AuthProvider", () => {
  afterEach(() => {
    localStorage.clear();
    sessionStorage.clear();
    vi.restoreAllMocks();
    // ?demo=1 等の query が他 test に漏れないよう URL を戻す。
    window.history.replaceState({}, "", "/");
  });

  it("should be ready=true with no session in initial state", () => {
    const { result } = renderAuth(devConfig);
    expect(result.current.ready).toBe(true);
    expect(result.current.session).toBeNull();
  });

  it("should issue a mock session on login with dev config", async () => {
    const { result } = renderAuth(devConfig);
    await act(async () => {
      await result.current.login("abc-123-team");
    });
    expect(result.current.session).not.toBeNull();
    expect(result.current.session?.teamId).toMatch(/^team-/);
  });

  it("should throw and not change session when passed a whitespace-only key", async () => {
    const { result } = renderAuth(devConfig);
    await act(async () => {
      // Issue #873: regex regression を回避。
      await expect(result.current.login("   ")).rejects.toMatchObject({
        message: expect.stringContaining("EMPTY_TEAM_LOGIN_KEY"),
      });
    });
    expect(result.current.session).toBeNull();
  });

  it("should issue a session without crashing for a Unicode (Japanese) key", async () => {
    const { result } = renderAuth(devConfig);
    await act(async () => {
      await result.current.login("日本語キー");
    });
    expect(result.current.session).not.toBeNull();
    expect(result.current.session?.teamId).toMatch(/^team-/);
  });

  it("should clear the session on logout", async () => {
    const { result } = renderAuth(devConfig);
    await act(async () => {
      await result.current.login("abc-123-team");
    });
    expect(result.current.session).not.toBeNull();
    await act(async () => {
      result.current.logout();
    });
    expect(result.current.session).toBeNull();
  });

  it("backend mode: should exchange the login key and keep only the issued session (#3529)", async () => {
    const network = portalNetwork();
    const { result } = renderAuth(prodConfig);
    await act(async () => {
      await result.current.login(LOGIN_KEY);
    });
    expect(result.current.session).toMatchObject({
      sessionToken: SESSION.token,
      expiresAt: SESSION.expiresAt,
      teamId: "T1",
      teamName: "Alpha",
      eventId: "EV1",
    });
    expect(network.mock.calls.map(([url, init]) => [String(url), bearerOf(init)])).toEqual([
      ["https://api.example.com/prod/portal/session", `Bearer ${LOGIN_KEY}`],
      ["https://api.example.com/prod/portal/me", `Bearer ${SESSION.token}`],
    ]);
    const stored = JSON.stringify([{ ...localStorage }, { ...sessionStorage }]);
    expect(stored).toContain(SESSION.token);
    expect(stored).not.toContain(LOGIN_KEY);
  });

  it("backend mode: should end the session just before the server expiry and say so (#3529)", async () => {
    vi.useFakeTimers();
    try {
      const expiresAt = Date.now() + 60 * 60 * 1000;
      const network = portalNetwork({ expiresAt });
      const { result } = renderAuth({ ...prodConfig, publicWebSessions: true });
      await act(async () => {
        await result.current.login(LOGIN_KEY);
      });
      act(() => void vi.advanceTimersByTime(59 * 60 * 1000));
      expect(result.current.session).not.toBeNull();
      act(() => void vi.advanceTimersByTime(60 * 1000));
      expect(result.current.session).toBeNull();
      expect(result.current.sessionEnded).toBe(true);
      expect(localStorage).toHaveLength(0);
      expect(String(network.mock.calls.at(-1)?.[0])).toContain("/portal/me/public-web/logout");
      await act(async () => {
        await result.current.login(LOGIN_KEY);
      });
      expect(result.current.sessionEnded).toBe(false);
      act(() => result.current.logout());
      expect(result.current.sessionEnded).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ["cloud", prodConfig, []],
    [
      "local host",
      { ...prodConfig, publicWebSessions: true },
      ["https://api.example.com/prod/portal/me/public-web/logout"],
    ],
  ] as const)(
    "%s logout revokes published Web sessions only where the host serves them",
    async (_host, config, revocations) => {
      const fetchMock = portalNetwork();
      const { result } = renderAuth(config);
      await act(async () => {
        await result.current.login(LOGIN_KEY);
      });
      fetchMock.mockClear();
      act(() => {
        result.current.logout();
      });
      expect(fetchMock.mock.calls.map(([url]) => String(url))).toEqual(revocations);
      expect(result.current.session).toBeNull();
    },
  );

  it("backend mode: should throw PortalAuthError on 401 and not change session", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response("", { status: 401 })));
    const { result } = renderAuth(prodConfig);
    await act(async () => {
      // Issue #873: regex regression を回避。
      await expect(result.current.login(LOGIN_KEY)).rejects.toMatchObject({
        message: expect.stringContaining("チームログインキーが無効"),
      });
    });
    expect(result.current.session).toBeNull();
  });

  it("should throw an error when useAuth() is called outside the Provider", () => {
    expect(() => renderHook(() => useAuth())).toThrow(/AuthProvider/);
  });

  it("backend mode: should wrap a non-auth exchange failure as a login error", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new Error("network down")));
    const { result } = renderAuth(prodConfig);
    await act(async () => {
      await expect(result.current.login(LOGIN_KEY)).rejects.toBeInstanceOf(Error);
    });
    expect(result.current.session).toBeNull();
  });

  it("backend mode: should fall back to placeholders when team fields are absent", async () => {
    portalNetwork({ team: { teamName: "Alpha" } });
    const { result } = renderAuth(prodConfig);
    await act(async () => {
      await result.current.login(LOGIN_KEY);
    });
    expect(result.current.session?.teamId).toBe("(unknown)");
    expect(result.current.session?.eventId).toBe("(unknown)");
  });

  it("dev-mock + ?demo=1: should auto-login a fixed demo team", async () => {
    window.history.replaceState({}, "", "/?demo=1");
    const { result } = renderAuth(devConfig);
    // #2707: auto-login 完了までは pending (= RequireAuth が /login へ逃がさない)。
    expect(result.current.demoLoginPending).toBe(true);
    await waitFor(() => expect(result.current.session).not.toBeNull());
    expect(result.current.session?.teamId).toMatch(/^team-/);
    expect(result.current.demoLoginPending).toBe(false);
  });

  it("backend + ?demo=1: should keep demoLoginPending false (= force the login form)", () => {
    window.history.replaceState({}, "", "/?demo=1");
    const { result } = renderAuth(prodConfig);
    expect(result.current.demoLoginPending).toBe(false);
    expect(result.current.session).toBeNull();
  });

  describe("updateSession", () => {
    it("should patch teamName and/or teamNameSetByCompetitor and persist", async () => {
      const { result } = renderAuth(devConfig);
      await act(async () => {
        await result.current.login("abc-123-team");
      });
      act(() =>
        result.current.updateSession({ teamName: "Renamed", teamNameSetByCompetitor: true }),
      );
      expect(result.current.session?.teamName).toBe("Renamed");
      // 片方だけの patch も通る (= 各 spread 分岐)。
      act(() => result.current.updateSession({ teamName: "Again" }));
      expect(result.current.session?.teamName).toBe("Again");
      act(() => result.current.updateSession({ teamNameSetByCompetitor: false }));
      expect(result.current.session?.teamNameSetByCompetitor).toBe(false);
    });

    it("should be a no-op when there is no session", () => {
      const { result } = renderAuth(devConfig);
      act(() => result.current.updateSession({ teamName: "X" }));
      expect(result.current.session).toBeNull();
    });
  });

  describe("Issue #859: idle timeout (6 hours)", () => {
    it("should not logout after 5h 59min elapsed (= tolerate long idle during competition)", async () => {
      vi.useFakeTimers();
      try {
        const { result } = renderAuth(devConfig);
        await act(async () => {
          await result.current.login("abc-123-team");
        });
        expect(result.current.session).not.toBeNull();

        await act(async () => {
          vi.advanceTimersByTime(5 * 60 * 60 * 1000 + 59 * 60 * 1000);
          await Promise.resolve();
        });
        // 6h 未満ではまだ session 維持
        expect(result.current.session).not.toBeNull();
      } finally {
        vi.useRealTimers();
      }
    });

    it("should auto-logout after 6h of inactivity (= safety valve after competition)", async () => {
      vi.useFakeTimers();
      try {
        const { result } = renderAuth(devConfig);
        await act(async () => {
          await result.current.login("abc-123-team");
        });
        expect(result.current.session).not.toBeNull();

        await act(async () => {
          vi.advanceTimersByTime(6 * 60 * 60 * 1000 + 1000);
          await Promise.resolve();
        });
        expect(result.current.session).toBeNull();
      } finally {
        vi.useRealTimers();
      }
    });

    it("should reset the 6h timer on user activity", async () => {
      vi.useFakeTimers();
      try {
        const { result } = renderAuth(devConfig);
        await act(async () => {
          await result.current.login("abc-123-team");
        });

        // 5h 経過 → keydown で reset → 5h 59min 経過 (合計 10h 59min) でも logout しない
        await act(async () => {
          vi.advanceTimersByTime(5 * 60 * 60 * 1000);
          await Promise.resolve();
        });
        await act(async () => {
          window.dispatchEvent(new KeyboardEvent("keydown"));
          await Promise.resolve();
        });
        await act(async () => {
          vi.advanceTimersByTime(5 * 60 * 60 * 1000 + 59 * 60 * 1000);
          await Promise.resolve();
        });
        expect(result.current.session).not.toBeNull();

        // 残り 1 min 進めて (= reset 後 6h 経過) logout 発火
        await act(async () => {
          vi.advanceTimersByTime(2 * 60 * 1000);
          await Promise.resolve();
        });
        expect(result.current.session).toBeNull();
      } finally {
        vi.useRealTimers();
      }
    });
  });
});
