import type { SideNavigationProps } from "@cloudscape-design/components/side-navigation";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { LeaderboardResponse, ParticipantTeamView } from "../../src/api/portal-client";
import type { AppConfig } from "../../src/config";
import type { LocaleCode } from "../../src/i18n";

/**
 * AppLayout: pure helper / utility builder (formatTopNavScore / formatTopNavRank /
 * isSupportedLocaleId / buildProfileMenuItems / handleProfileMenuClick / buildLocaleUtility /
 * buildScoreRankUtility / buildProfileUtility) と、 ShellLayout component の render
 * (session 有無 / cloudMode 別 offline alert / 未読 badge / sidenav navigate) を pin する。
 * 共有 hook と TeamViewProvider・CountdownTimer は mock。
 */
const { mockAuth, mockTeamView, mockNav, mockLocale, mockSetLocale, mockConsoleAccess } =
  vi.hoisted(() => ({
    mockAuth: vi.fn(),
    mockTeamView: vi.fn(),
    mockNav: vi.fn(),
    mockLocale: { value: "en" as LocaleCode },
    mockSetLocale: vi.fn(),
    mockConsoleAccess: vi.fn(),
  }));

vi.mock("react-router", () => ({
  useLocation: () => ({ pathname: "/" }),
  useNavigate: () => mockNav,
}));
vi.mock("../../src/auth/AuthProvider", () => ({ useAuth: mockAuth }));
vi.mock("../../src/auth/TeamViewProvider", () => ({
  TeamViewProvider: ({ children }: { children: React.ReactNode }) => children,
  useTeamView: mockTeamView,
}));
// useConsoleAccess (Issue #1919) の openConsole / error は SsoCredentials.test で hook 実体を
// 検証済み。ここでは shell 配線 (常設 utility + open 失敗の Alert 表示) だけを見るため mock する。
vi.mock("../../src/components/useConsoleAccess", () => ({ useConsoleAccess: mockConsoleAccess }));
vi.mock("../../src/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/i18n")>();
  return {
    ...actual,
    useI18n: () => ({
      locale: mockLocale.value,
      setLocale: mockSetLocale,
      t: (key: string, params?: Readonly<Record<string, string | number>>) =>
        params ? `${key}|${JSON.stringify(params)}` : key,
    }),
  };
});
vi.mock("../../src/components/CountdownTimer", () => ({ CountdownTimer: () => null }));

const {
  buildProfileMenuItems,
  formatTopNavRank,
  formatTopNavScore,
  handleProfileMenuClick,
  buildScoreRankUtility,
  buildAutoRefreshUtility,
  buildRefreshLatestUtility,
  buildConsoleUtility,
  buildProfileUtility,
  buildSideNavItems,
  handleSideNavFollow,
  ShellLayout,
} = await import("../../src/components/AppLayout");

function teamView(scores: readonly number[]): ParticipantTeamView {
  return {
    team: { teamName: "Blue", teamNameSetByCompetitor: true },
    problems: scores.map((score, index) => ({
      jobId: `job-${index}`,
      problemId: `problem-${index}`,
      region: "ap-northeast-1",
      awsAccountId: "123456789012",
      status: "COMPLETE",
      stackOutputs: {},
      expiresAt: 0,
      score,
      deployLog: { cursor: "0", entries: [] },
    })),
  } satisfies ParticipantTeamView;
}

function simulatorTeamView(scores: readonly number[]): ParticipantTeamView {
  const view = teamView(scores);
  return {
    ...view,
    problems: view.problems.map((problem) => ({
      ...problem,
      provider: "aws",
      accessCapabilities: ["console"],
      consoleKind: "simulator",
    })),
  };
}

function leaderboard(entries: LeaderboardResponse["entries"]): LeaderboardResponse {
  return { eventId: "event-1", entries } satisfies LeaderboardResponse;
}

// ── pure helpers (existing coverage, kept) ───────────────────────────────────
describe("AppLayout top navigation helpers", () => {
  it("should display the sum of fetched scores in backend mode", () => {
    expect(formatTopNavScore("backend", teamView([10, 15, -3]))).toBe("22 pt");
  });

  it("should display the score fallback when backend has not loaded or in mock mode", () => {
    expect(formatTopNavScore("backend", null)).toBe("…");
    expect(formatTopNavScore("dev-mock", teamView([10]))).toBe("—");
  });

  it("should display own team rank and total team count in backend mode", () => {
    expect(
      formatTopNavRank(
        "backend",
        leaderboard([
          {
            rank: 1,
            teamId: "team-a",
            teamName: "Blue",
            score: 100,
            completedProblems: 1,
            totalProblems: 2,
            isMyTeam: true,
          },
          {
            rank: 2,
            teamId: "team-b",
            teamName: "Red",
            score: 80,
            completedProblems: 1,
            totalProblems: 2,
            isMyTeam: false,
          },
        ]),
        false,
      ),
    ).toBe("1/2");
  });

  it("should display a state-appropriate fallback when rank is unavailable", () => {
    expect(formatTopNavRank("dev-mock", null, false)).toBe("—");
    expect(formatTopNavRank("backend", null, true)).toBe("—");
    expect(formatTopNavRank("backend", null, false)).toBe("…");
    expect(formatTopNavRank("backend", leaderboard([]), false)).toBe("…");
  });
});

describe("profile dropdown menu (Issue #1191)", () => {
  it("should list change_team_name before logout so the destructive action is visually last", () => {
    expect(buildProfileMenuItems((key) => `<${key}>`)).toEqual([
      { id: "change_team_name", text: "<nav.change_team_name>" },
      { id: "logout", text: "<nav.sign_out>" },
    ]);
  });

  it("should navigate to /setup when the change_team_name item is clicked", () => {
    const logout = vi.fn();
    const navigate = vi.fn();
    handleProfileMenuClick("change_team_name", { logout, navigate });
    expect(navigate).toHaveBeenCalledWith("/setup");
    expect(logout).not.toHaveBeenCalled();
  });

  it("should logout and navigate to /login when the logout item is clicked", () => {
    const logout = vi.fn();
    const navigate = vi.fn();
    handleProfileMenuClick("logout", { logout, navigate });
    expect(logout).toHaveBeenCalledOnce();
    expect(navigate).toHaveBeenCalledWith("/login");
  });

  it("lets a member of several teams go back to their choice", () => {
    const [logout, navigate, leaveTeam] = [vi.fn(), vi.fn(), vi.fn()];
    const ids = buildProfileMenuItems((key) => key, false, true).map((item) => item.id);
    expect(ids).toEqual(["switch_team", "logout"]);
    handleProfileMenuClick("switch_team", { logout, navigate, leaveTeam });
    expect(leaveTeam).toHaveBeenCalledOnce();
    expect(navigate).toHaveBeenCalledWith("/login");
    expect(logout).not.toHaveBeenCalled();
  });

  it("should ignore unknown menu item ids without side effects", () => {
    const logout = vi.fn();
    const navigate = vi.fn();
    handleProfileMenuClick("does-not-exist", { logout, navigate });
    expect(logout).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
  });
});

// ── utility builders (callbacks unit-tested directly) ────────────────────────
type MenuUtil = Extract<ReturnType<typeof buildProfileUtility>, { type: "menu-dropdown" }>;
type ButtonUtil = Extract<ReturnType<typeof buildScoreRankUtility>, { type: "button" }>;

describe("utility builders", () => {
  it("should build a score/rank button that navigates to /scoreboard", () => {
    const navigate = vi.fn();
    const u = buildScoreRankUtility("22 pt", "1/2", navigate) as ButtonUtil;
    expect(u.text).toContain("22 pt");
    expect(u.text).toContain("1/2");
    u.onClick?.({} as never);
    expect(navigate).toHaveBeenCalledWith("/scoreboard");
  });

  it("should build a refresh-latest button that runs the shared refresh", () => {
    const refresh = vi.fn();
    const u = buildRefreshLatestUtility(refresh, (k) => k) as ButtonUtil;
    expect(u.text).toBe("nav.refresh_latest");
    u.onClick?.({} as never);
    expect(refresh).toHaveBeenCalledOnce();
  });

  it("should build an auto-refresh toggle button with off as the default label", () => {
    const setAuto = vi.fn();
    const off = buildAutoRefreshUtility(false, setAuto, (k) => k) as ButtonUtil;
    expect(off.text).toBe("nav.auto_refresh_off");
    off.onClick?.({} as never);
    expect(setAuto).toHaveBeenCalledWith(true);

    const on = buildAutoRefreshUtility(true, setAuto, (k) => k) as ButtonUtil;
    expect(on.text).toBe("nav.auto_refresh_on");
    on.onClick?.({} as never);
    expect(setAuto).toHaveBeenCalledWith(false);
  });

  it("should build a profile dropdown that dispatches menu clicks", () => {
    const logout = vi.fn();
    const navigate = vi.fn();
    const u = buildProfileUtility("Blue", logout, navigate, (k) => k) as MenuUtil;
    expect(u.text).toBe("Blue");
    u.onItemClick?.({ detail: { id: "logout" } } as never);
    expect(logout).toHaveBeenCalled();
    expect(navigate).toHaveBeenCalledWith("/login");
  });

  it("should build a console button that opens the only deployable problem (Issue #1919)", () => {
    const openConsole = vi.fn();
    const navigate = vi.fn();
    const u = buildConsoleUtility(
      [{ jobId: "job-1", problemId: "p-a", awsAccountId: "111122223333" }],
      openConsole,
      navigate,
      (k) => k,
    ) as ButtonUtil;
    expect(u.text).toBe("nav.open_console");
    u.onClick?.({} as never);
    expect(openConsole).toHaveBeenCalledWith("job-1");
    expect(navigate).not.toHaveBeenCalled();
  });

  it("should route a console button to the SSO page when nothing is deployable", () => {
    const openConsole = vi.fn();
    const navigate = vi.fn();
    const u = buildConsoleUtility(
      [{ jobId: "job-1", problemId: "p-a", awsAccountId: undefined }],
      openConsole,
      navigate,
      (k) => k,
    ) as ButtonUtil;
    u.onClick?.({} as never);
    expect(navigate).toHaveBeenCalledWith("/tools/sso");
    expect(openConsole).not.toHaveBeenCalled();
  });

  it("should build a console dropdown over deployable problems and open the picked one", () => {
    const openConsole = vi.fn();
    const navigate = vi.fn();
    const u = buildConsoleUtility(
      [
        { jobId: "job-1", problemId: "p-a", awsAccountId: "111122223333" },
        { jobId: "job-2", problemId: "p-b", awsAccountId: "444455556666" },
        { jobId: "job-3", problemId: "p-c", awsAccountId: undefined },
      ],
      openConsole,
      navigate,
      (k) => k,
    ) as MenuUtil;
    expect(u.text).toBe("nav.open_console");
    expect(u.items).toEqual([
      { id: "job-1", text: "p-a" },
      { id: "job-2", text: "p-b" },
    ]);
    u.onItemClick?.({ detail: { id: "job-2" } } as never);
    expect(openConsole).toHaveBeenCalledWith("job-2");
  });

  it("[#2234] should exclude non-AWS problems from the console utility (provider gate)", () => {
    const openConsole = vi.fn();
    const navigate = vi.fn();
    const u = buildConsoleUtility(
      [
        { jobId: "job-aws", problemId: "p-aws", awsAccountId: "111122223333" },
        // 非 AWS 行も deploy request 由来の awsAccountId を持つ — provider でゲートされること
        {
          jobId: "job-skr",
          problemId: "p-sakura",
          awsAccountId: "111122223333",
          provider: "sakura",
        },
      ],
      openConsole,
      navigate,
      (k) => k,
    ) as ButtonUtil;
    // aws 1 件だけが consolable → dropdown ではなく単一 button でその問題を開く
    u.onClick?.({} as never);
    expect(openConsole).toHaveBeenCalledWith("job-aws");
  });

  it("[#2234] should route to the SSO page when only non-AWS problems are deployed", () => {
    const openConsole = vi.fn();
    const navigate = vi.fn();
    const u = buildConsoleUtility(
      [{ jobId: "job-gcp", problemId: "p-gcp", awsAccountId: "111122223333", provider: "gcp" }],
      openConsole,
      navigate,
      (k) => k,
    ) as ButtonUtil;
    u.onClick?.({} as never);
    expect(navigate).toHaveBeenCalledWith("/tools/sso");
    expect(openConsole).not.toHaveBeenCalled();
  });

  it("should navigate for internal links and defer to the browser for external ones", () => {
    const navigate = vi.fn();
    const setLocale = vi.fn();
    const preventDefault = vi.fn();
    handleSideNavFollow(
      { preventDefault, detail: { external: false, href: "/x" } },
      navigate,
      setLocale,
    );
    expect(preventDefault).toHaveBeenCalled();
    expect(navigate).toHaveBeenCalledWith("/x");
    expect(setLocale).not.toHaveBeenCalled();

    navigate.mockClear();
    preventDefault.mockClear();
    handleSideNavFollow(
      { preventDefault, detail: { external: true, href: "https://ext" } },
      navigate,
      setLocale,
    );
    expect(preventDefault).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
  });

  it("should switch the locale instead of navigating for #locale- links (#2711 follow-up)", () => {
    const navigate = vi.fn();
    const setLocale = vi.fn();
    const preventDefault = vi.fn();
    handleSideNavFollow(
      { preventDefault, detail: { external: false, href: "#locale-ja" } },
      navigate,
      setLocale,
    );
    expect(preventDefault).toHaveBeenCalled();
    expect(setLocale).toHaveBeenCalledWith("ja");
    expect(navigate).not.toHaveBeenCalled();
  });

  it("should fall through to navigate for an unknown #locale- code (type guard)", () => {
    const navigate = vi.fn();
    const setLocale = vi.fn();
    handleSideNavFollow(
      { preventDefault: vi.fn(), detail: { external: false, href: "#locale-xx" } },
      navigate,
      setLocale,
    );
    expect(setLocale).not.toHaveBeenCalled();
    expect(navigate).toHaveBeenCalledWith("#locale-xx");
  });
});

// ── side navigation items (Issue #2474) ─────────────────────────────────────
const sectionByText = (items: SideNavigationProps.Item[], text: string) =>
  items.find((i): i is SideNavigationProps.Section => i.type === "section" && i.text === text);

const linkHrefs = (section: SideNavigationProps.Section | undefined) =>
  (section?.items ?? []).map((i) => ("href" in i ? i.href : undefined));

describe("buildSideNavItems (Issue #2474 local nav pruning)", () => {
  it("hides notification navigation when the hosting API does not provide it", () => {
    const items = buildSideNavItems(10, (key) => key, "real", "en", true, false);
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).not.toContain("/notifications");
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).toContain("/score-events");
  });

  it("should omit the Tools section and the notifications link in local cloud mode", () => {
    const items = buildSideNavItems(0, (k) => k, "local", "ja", false);
    // Tools (SSO 資格情報) セクションは丸ごと省く。
    expect(sectionByText(items, "nav.tools_section")).toBeUndefined();
    // Event セクションは home / scoreboard / score-events のみで notifications 無し。
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).toEqual([
      "/",
      "/scoreboard",
      "/score-events",
    ]);
    // Quests セクションは維持。
    expect(sectionByText(items, "nav.quests_section")).toBeDefined();
  });

  it("should keep the Tools section and notifications link in real cloud mode (regression guard)", () => {
    const items = buildSideNavItems(0, (k) => k, "real", "ja", true);
    expect(sectionByText(items, "nav.tools_section")).toBeDefined();
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).toContain("/notifications");
  });

  it("should keep the Tools section and notifications link in mock cloud mode (regression guard)", () => {
    const items = buildSideNavItems(0, (k) => k, "mock", "ja", true);
    expect(sectionByText(items, "nav.tools_section")).toBeDefined();
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).toContain("/notifications");
  });

  it("should omit the Tools section for the local-host build (real cloud mode, showsAwsFeatures=false)", () => {
    const items = buildSideNavItems(0, (k) => k, "real", "ja", false);
    expect(sectionByText(items, "nav.tools_section")).toBeUndefined();
    // notifications is unrelated to hasAws (only cloudMode === "local" hides it).
    expect(linkHrefs(sectionByText(items, "nav.event_section"))).toContain("/notifications");
  });

  it("should append a language section with #locale- links in every cloud mode (#2711 follow-up)", () => {
    for (const cloudMode of ["local", "mock", "real"] as const) {
      const items = buildSideNavItems(0, (k) => k, cloudMode, "ja", true);
      const language = sectionByText(items, "nav.language_section");
      expect(language).toBeDefined();
      expect(linkHrefs(language)).toEqual(["#locale-ja", "#locale-en"]);
    }
  });

  it("should mark only the active locale with a checkmark in the language section", () => {
    const language = sectionByText(
      buildSideNavItems(0, (k) => k, "real", "en", true),
      "nav.language_section",
    );
    const texts = (language?.items ?? []).map((i) => ("text" in i ? i.text : undefined));
    expect(texts).toEqual(["日本語", "✓ English"]);
  });
});

// ── ShellLayout component render ─────────────────────────────────────────────
const tv = (over: Record<string, unknown> = {}) => ({
  view: null,
  leaderboard: null,
  leaderboardNoEvent: false,
  unreadNotificationCount: 0,
  refresh: vi.fn(),
  autoRefreshEnabled: false,
  setAutoRefreshEnabled: vi.fn(),
  ...over,
});

const config = (over: Partial<AppConfig> = {}) =>
  ({
    apiBaseUrl: "https://api.example.com",
    eventTitle: "Test event",
    eventRegion: "ap-northeast-1",
    mode: "backend",
    cloudMode: "real",
    ...over,
  }) as AppConfig;

const renderShell = (configOver: Partial<AppConfig> = {}) =>
  render(
    <ShellLayout config={config(configOver)}>
      <div>child-content</div>
    </ShellLayout>,
  );

beforeAll(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});

const consoleAccess = (over: Record<string, unknown> = {}) => ({
  openConsole: vi.fn(),
  pending: null,
  error: null,
  dismissError: vi.fn(),
  ...over,
});

beforeEach(() => {
  mockNav.mockClear();
  mockSetLocale.mockClear();
  mockLocale.value = "en";
  mockAuth.mockReturnValue({ session: { teamName: "Blue" }, logout: vi.fn() });
  mockTeamView.mockReturnValue(tv({ view: teamView([10, 15]) }));
  mockConsoleAccess.mockReturnValue(consoleAccess());
});

afterEach(() => vi.clearAllMocks());

describe("ShellLayout", () => {
  it("should render the event title as the header identifier, with the brand on the mark (#2662)", () => {
    renderShell();
    expect(screen.getAllByText("Test event").length).toBeGreaterThan(0);
    expect(screen.queryByText("TenkaCloud · Test event")).not.toBeInTheDocument();
  });

  it("should keep a long event name as the title rather than sacrificing it to the brand (#2662)", () => {
    const longEventTitle =
      "第 12 回 天下一クラウドチャレンジ 全国大会 本選 ラウンド 3 — 本番環境ハードニング";
    renderShell({ eventTitle: longEventTitle });
    expect(screen.getAllByText(longEventTitle).length).toBeGreaterThan(0);
  });

  it("should render children and the team profile when signed in", () => {
    renderShell();
    expect(screen.getByText("child-content")).toBeInTheDocument();
    // profile utility text (TopNavigation は responsive で複数箇所に出す)
    expect(screen.getAllByText("Blue").length).toBeGreaterThan(0);
    expect(screen.queryByText("app.no_session")).not.toBeInTheDocument();
  });

  it("should show the no-session warning and only the locale switcher when signed out", () => {
    mockAuth.mockReturnValue({ session: null, logout: vi.fn() });
    renderShell();
    expect(screen.getByText("app.no_session")).toBeInTheDocument();
    expect(screen.getByText("child-content")).toBeInTheDocument();
    expect(screen.queryByText("Blue")).not.toBeInTheDocument();
  });

  it("should keep the AWS Console entry always present in the top nav when signed in (Issue #1919)", () => {
    renderShell();
    expect(screen.getAllByText("nav.open_console").length).toBeGreaterThan(0);
  });

  it("offers no environment access and no rename to a read-only division key (#3591)", () => {
    const view = simulatorTeamView([10]);
    const division = {
      division: "ai",
      actor: "human",
      readOnly: true,
      agentModel: "shared-model",
      agentBudget: "5 USD",
      recovery: [],
    } as const;
    mockTeamView.mockReturnValue(tv({ view: { ...view, division } }));
    const profileMenu = () => {
      fireEvent.click(screen.getByRole("button", { name: "Blue" }));
      return screen.getAllByRole("menuitem").map((item) => item.textContent);
    };
    const { unmount } = renderShell();
    expect(screen.queryByText("nav.open_simulator_console")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.sso_credentials")).not.toBeInTheDocument();
    expect(profileMenu()).toEqual(["nav.sign_out"]);
    unmount();

    mockTeamView.mockReturnValue(
      tv({ view: { ...view, division: { ...division, readOnly: false } } }),
    );
    renderShell();
    expect(screen.getAllByText("nav.open_simulator_console").length).toBeGreaterThan(0);
    expect(profileMenu()).toEqual(["nav.change_team_name", "nav.sign_out"]);
  });

  it("opens the single Simulator Console again when its shortcut is clicked repeatedly", () => {
    const openConsole = vi.fn();
    mockConsoleAccess.mockReturnValue(consoleAccess({ openConsole }));
    mockTeamView.mockReturnValue(tv({ view: simulatorTeamView([10]) }));
    renderShell();

    const shortcut = screen.getByRole("button", { name: "nav.open_simulator_console" });
    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    fireEvent.click(shortcut);
    fireEvent.click(shortcut);
    expect(openConsole.mock.calls).toEqual([["job-0"], ["job-0"]]);
    expect(mockNav).not.toHaveBeenCalled();
  });

  it("keeps the Simulator label and routes to access details when its account is unavailable", () => {
    const openConsole = vi.fn();
    const view = simulatorTeamView([10]);
    mockConsoleAccess.mockReturnValue(consoleAccess({ openConsole }));
    mockTeamView.mockReturnValue(
      tv({
        view: {
          ...view,
          problems: view.problems.map((problem) => ({ ...problem, awsAccountId: undefined })),
        },
      }),
    );
    renderShell();

    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "nav.open_simulator_console" }));
    expect(mockNav.mock.calls).toEqual([["/tools/sso"]]);
    expect(openConsole).not.toHaveBeenCalled();
  });

  it("lists only available Simulator Consoles and opens each newly selected job", () => {
    const openConsole = vi.fn();
    const view = simulatorTeamView([10, 20]);
    mockConsoleAccess.mockReturnValue(consoleAccess({ openConsole }));
    mockTeamView.mockReturnValue(
      tv({
        view: {
          ...view,
          problems: [
            ...view.problems,
            {
              ...view.problems[0],
              jobId: "pending-aws",
              problemId: "pending-aws-problem",
              consoleKind: undefined,
              awsAccountId: undefined,
            },
            {
              ...view.problems[0],
              jobId: "blocked-simulator",
              problemId: "blocked-simulator-problem",
              accessCapabilities: [],
            },
          ],
        },
      }),
    );
    renderShell();

    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    const shortcut = screen.getByRole("button", { name: "nav.open_simulator_console" });
    fireEvent.click(shortcut);
    expect(screen.queryByText("pending-aws-problem")).not.toBeInTheDocument();
    expect(screen.queryByText("blocked-simulator-problem")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("menuitem", { name: "problem-1" }));
    fireEvent.click(shortcut);
    fireEvent.click(screen.getByRole("menuitem", { name: "problem-0" }));
    expect(openConsole.mock.calls).toEqual([["job-1"], ["job-0"]]);
    expect(mockNav).not.toHaveBeenCalled();
  });

  it("keeps the AWS Console label for a mixed menu and opens either kind by its selected job", () => {
    const openConsole = vi.fn();
    const view = simulatorTeamView([10]);
    const awsView = teamView([0, 20]);
    mockConsoleAccess.mockReturnValue(consoleAccess({ openConsole }));
    mockTeamView.mockReturnValue(
      tv({ view: { ...view, problems: [...view.problems, awsView.problems[1]] } }),
    );
    renderShell();

    expect(screen.queryByText("nav.open_simulator_console")).not.toBeInTheDocument();
    const shortcut = screen.getByRole("button", { name: "nav.open_console" });
    fireEvent.click(shortcut);
    fireEvent.click(screen.getByRole("menuitem", { name: "problem-0" }));
    fireEvent.click(shortcut);
    fireEvent.click(screen.getByRole("menuitem", { name: "problem-1" }));
    expect(openConsole.mock.calls).toEqual([["job-0"], ["job-1"]]);
    expect(mockNav).not.toHaveBeenCalled();
  });

  it.each([{ capabilities: ["cli-credentials"] }, { capabilities: [] }])(
    "hides the global Console shortcut for explicit capabilities %j",
    ({ capabilities }) => {
      const view = teamView([10]);
      mockTeamView.mockReturnValue(
        tv({
          view: {
            ...view,
            problems: view.problems.map((problem) => ({
              ...problem,
              accessCapabilities: capabilities,
            })),
          },
        }),
      );
      renderShell();
      expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    },
  );
  it("hides irrelevant external-cloud tools for a native-only event", () => {
    const view = teamView([10]);
    mockTeamView.mockReturnValue(
      tv({
        view: {
          ...view,
          problems: view.problems.map((problem) => ({
            ...problem,
            runtimeKind: "coordination",
            coordination: true,
            region: undefined,
            awsAccountId: undefined,
            accessCapabilities: [],
          })),
        },
      }),
    );
    renderShell();
    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.sso_credentials")).not.toBeInTheDocument();
    expect(screen.getByText("nav.problems")).toBeInTheDocument();
  });
  it("should not render the AWS Console entry when signed out", () => {
    mockAuth.mockReturnValue({ session: null, logout: vi.fn() });
    renderShell();
    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
  });

  it("should surface a console open failure as a dismissible error alert", () => {
    const dismissError = vi.fn();
    mockConsoleAccess.mockReturnValue(
      consoleAccess({ error: { message: "boom", isMock: false }, dismissError }),
    );
    renderShell();
    expect(screen.getByText("sso_credentials.open_failed_header")).toBeInTheDocument();
    expect(screen.getByText("boom")).toBeInTheDocument();
  });

  it("should surface a mock-mode console block as an info alert", () => {
    mockConsoleAccess.mockReturnValue(
      consoleAccess({ error: { message: "mock blocked", isMock: true } }),
    );
    renderShell();
    expect(screen.getByText("sso_credentials.mock_open_header")).toBeInTheDocument();
    expect(screen.getByText("mock blocked")).toBeInTheDocument();
  });

  it("should navigate via the side navigation onFollow handler", () => {
    renderShell();
    fireEvent.click(screen.getByText("nav.scoreboard"));
    expect(mockNav).toHaveBeenCalledWith("/scoreboard");
  });

  it("should switch the locale from the side navigation language section (#2711 follow-up)", () => {
    renderShell();
    // locale=en なので未選択側の 「日本語」 link が side nav に出る (TopNavigation の
    // 計測用 hidden 複製と衝突しないよう aria-hidden 外の要素を選ぶ)。 click は setLocale で
    // あり画面遷移しない。
    const jaLink = screen
      .getAllByText("日本語")
      .find((el) => el.closest('[aria-hidden="true"]') === null);
    expect(jaLink).toBeDefined();
    fireEvent.click(jaLink as HTMLElement);
    expect(mockSetLocale).toHaveBeenCalledWith("ja");
    expect(mockNav).not.toHaveBeenCalled();
  });

  it("should not render an offline alert in real cloud mode", () => {
    renderShell({ cloudMode: "real" });
    expect(screen.queryByText("app.mock_cloud_header")).not.toBeInTheDocument();
    expect(screen.queryByText("app.local_cloud_header")).not.toBeInTheDocument();
  });

  it("should render the mock cloud info alert", () => {
    renderShell({ cloudMode: "mock" });
    expect(screen.getByText("app.mock_cloud_header")).toBeInTheDocument();
  });

  it("should render the local cloud warning for the Docker container mode", () => {
    renderShell({ cloudMode: "local" });
    expect(screen.getByText("app.local_cloud_header")).toBeInTheDocument();
    expect(screen.getByText("app.local_cloud_body")).toBeInTheDocument();
  });

  it("should hide the AWS Console utility and AWS-only nav links in local cloud mode (Issue #2474)", () => {
    renderShell({ cloudMode: "local" });
    // 右上 AWS Console utility を出さない。
    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    // 左ナビの Tools (SSO 資格情報) / お知らせ (notifications) 導線も出さない。
    expect(screen.queryByText("nav.tools_section")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.sso_credentials")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.notifications")).not.toBeInTheDocument();
    // home / scoreboard など Event 導線は維持。
    expect(screen.getAllByText("nav.scoreboard").length).toBeGreaterThan(0);
  });

  it("should hide the AWS Console utility and Tools/SSO link for the local-host build (real cloud mode, hasAws=false)", () => {
    // local-host (`make host`/`bun start`, no AWS at all) deliberately keeps cloudMode "real"
    // to reuse the full competition portal (real team-key login, no self-paced UI), so this
    // must be driven by `hasAws: false` alone -- not by cloudMode.
    renderShell({ cloudMode: "real", hasAws: false });
    expect(screen.queryByText("nav.open_console")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.tools_section")).not.toBeInTheDocument();
    expect(screen.queryByText("nav.sso_credentials")).not.toBeInTheDocument();
    // notifications is unrelated to hasAws (only cloudMode === "local" hides it) and local-host
    // does have an operator/event, so it stays.
    expect(screen.getAllByText("nav.notifications").length).toBeGreaterThan(0);
    expect(screen.getAllByText("nav.scoreboard").length).toBeGreaterThan(0);
  });

  it("should show the unread notification count badge", () => {
    mockTeamView.mockReturnValue(tv({ view: teamView([10]), unreadNotificationCount: 5 }));
    renderShell();
    expect(screen.getByText("5")).toBeInTheDocument();
  });

  it("should clamp the unread badge to 99+", () => {
    mockTeamView.mockReturnValue(tv({ view: teamView([10]), unreadNotificationCount: 150 }));
    renderShell();
    expect(screen.getByText("99+")).toBeInTheDocument();
  });

  it("should render no unread badge when the count is zero", () => {
    mockTeamView.mockReturnValue(tv({ view: teamView([10]), unreadNotificationCount: 0 }));
    renderShell();
    expect(screen.queryByText("99+")).not.toBeInTheDocument();
  });

  it("should render refresh controls for signed-in sessions and call their handlers", () => {
    const refresh = vi.fn();
    const setAutoRefreshEnabled = vi.fn();
    mockTeamView.mockReturnValue(
      tv({ view: teamView([10]), refresh, autoRefreshEnabled: false, setAutoRefreshEnabled }),
    );
    renderShell();

    const refreshButton = screen
      .getAllByText("nav.refresh_latest")
      .find((el) => el.closest('[aria-hidden="true"]') === null);
    expect(refreshButton).toBeDefined();
    fireEvent.click(refreshButton as HTMLElement);
    expect(refresh).toHaveBeenCalledOnce();

    const autoRefreshButton = screen
      .getAllByText("nav.auto_refresh_off")
      .find((el) => el.closest('[aria-hidden="true"]') === null);
    expect(autoRefreshButton).toBeDefined();
    fireEvent.click(autoRefreshButton as HTMLElement);
    expect(setAutoRefreshEnabled).toHaveBeenCalledWith(true);
  });
});
