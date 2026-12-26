import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ParticipantProblemView } from "../../src/api/portal-client";
import type { ProblemCatalogEntry } from "../../src/data/problems";

/**
 * Quests: pure helper `renderSubmissionState` の全 status 分岐と、 QuestsPage component の
 * render (error / loading / category filter + counts / 未解決・解決済 section split / card の
 * category・difficulty badge + Link navigate) を pin する。 共有 hook と findProblemMetadata は
 * mock、 categoryOf (lib/category) は実物。
 */
const {
  mockTeamView,
  mockNav,
  mockIsMock,
  mockAppConfig,
  mockFindMeta,
  mockListCatalog,
  mockSetLocale,
  mockLocale,
} = vi.hoisted(() => ({
  mockTeamView: vi.fn(),
  mockNav: vi.fn(),
  mockIsMock: vi.fn(),
  mockAppConfig: vi.fn(),
  mockFindMeta: vi.fn(),
  mockListCatalog: vi.fn(),
  mockSetLocale: vi.fn(),
  mockLocale: { current: "ja" },
}));

vi.mock("react-router", () => ({ useNavigate: () => mockNav }));
vi.mock("../../src/auth/TeamViewProvider", () => ({ useTeamView: mockTeamView }));
vi.mock("../../src/config-context", () => ({
  useAppConfig: mockAppConfig,
  useIsMock: mockIsMock,
}));
vi.mock("../../src/i18n", () => ({
  useT: () => (key: string, params?: Readonly<Record<string, string | number>>) =>
    params ? `${key}|${JSON.stringify(params)}` : key,
  // [#2928] The hero and the quest guidance resolve a problem's display name, which is
  // locale-aware, so the stub must expose the locale too.
  useI18n: () => ({ locale: mockLocale.current, setLocale: mockSetLocale }),
}));
// Partial mock: only the catalog lookups are faked (this suite controls their fixtures
// directly); `resolveLocalizedNarrative` is the real implementation, so the en/ja name
// resolution the questCardTitle tests assert on is the production behavior, not a re-stated
// mock of it.
vi.mock("../../src/data/problems", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/data/problems")>()),
  findProblemMetadata: mockFindMeta,
  listProblemCatalog: mockListCatalog,
}));
vi.mock("@cloudscape-design/components/text-filter", () => ({
  default: ({
    filteringAriaLabel,
    filteringPlaceholder,
    filteringText,
    onChange,
  }: {
    filteringAriaLabel: string;
    filteringPlaceholder: string;
    filteringText: string;
    onChange: (event: { detail: { filteringText: string } }) => void;
  }) => (
    <input
      aria-label={filteringAriaLabel}
      placeholder={filteringPlaceholder}
      value={filteringText}
      onChange={(event) => onChange({ detail: { filteringText: event.currentTarget.value } })}
    />
  ),
}));
vi.mock("@cloudscape-design/components/select", () => ({
  default: ({
    ariaLabel,
    onChange,
    options,
    selectedOption,
  }: {
    ariaLabel: string;
    onChange: (event: { detail: { selectedOption: { label: string; value: string } } }) => void;
    options: readonly { label: string; value: string }[];
    selectedOption: { label: string; value: string };
  }) => (
    <select
      aria-label={ariaLabel}
      value={selectedOption.value}
      onChange={(event) => {
        const option = options.find((candidate) => candidate.value === event.currentTarget.value);
        if (option) onChange({ detail: { selectedOption: option } });
      }}
    >
      {options.map((option) => (
        <option key={option.value} value={option.value}>
          {option.label}
        </option>
      ))}
    </select>
  ),
}));

const { QuestsPage } = await import("../../src/pages/Quests");
// 抽出後も mock (findProblemMetadata 等) 適用後に読む必要があるので dynamic import のまま。
const { renderSubmissionState } = await import("../../src/pages/Quests.submission-state");
const { questCardTitle } = await import("../../src/pages/Quests.badges");

function problem(partial: Partial<ParticipantProblemView>): ParticipantProblemView {
  return {
    jobId: "job-x",
    problemId: "hello-world",
    region: "ap-northeast-1",
    awsAccountId: "999999999999",
    status: "COMPLETE",
    stackOutputs: {},
    expiresAt: 0,
    score: 0,
    deployLog: { cursor: "", entries: [] },
    ...partial,
  };
}

/**
 * [Issue #2965] courseId は引数で受ける。既定は既定推薦の対象になる講座にしてある。
 * 大学院レベルの暗号講座 (`advanced-cryptography-program`) は既定導線から外れたので、
 * それを既定値にすると「導線の仕組み」を見たい test まで巻き込んで落ちる。
 */
function alignedCatalogEntry(
  id: string,
  name: string,
  courseId = "ipa-web-security",
): ProblemCatalogEntry {
  return {
    id,
    name,
    category: "Challenge",
    status: "ready",
    visibility: "public",
    difficulty: 1,
    estimatedDuration: "20 min",
    shortDescription: "course problem",
    learningGoals: [],
    tags: [],
    endpoints: [],
    phases: [],
    disruptions: [],
    runtime: { provider: "docker", engine: "compose" },
    track: { id: "ac26", order: 10, chapter: "Fine-grained chapter" },
    courseAlignment: {
      courseId,
      edition: "2026",
      week: 1,
      role: "diagnostic",
      sources: [],
    },
  };
}

function pseudoT(key: string, params?: Readonly<Record<string, string | number>>): string {
  if (!params) return `[${key}]`;
  return `[${key}|${Object.entries(params)
    .map(([k, v]) => `${k}=${v}`)
    .join(",")}]`;
}

describe("renderSubmissionState scoring badge", () => {
  it("should show error type for FAILED deploys", () => {
    const s = renderSubmissionState(problem({ status: "FAILED" }), pseudoT);
    expect(s.type).toBe("error");
    expect(s.label).toBe("[quests.submission_failed]");
  });

  it("should show warning for EXPIRED and stopped for DELETED / AUTO_DELETED", () => {
    expect(renderSubmissionState(problem({ status: "EXPIRED" }), pseudoT).type).toBe("warning");
    expect(renderSubmissionState(problem({ status: "DELETED" }), pseudoT).type).toBe("stopped");
    expect(renderSubmissionState(problem({ status: "AUTO_DELETED" }), pseudoT).type).toBe(
      "stopped",
    );
  });

  it("should show in-progress type while the deploy is PENDING / IN_PROGRESS / DELETING", () => {
    expect(renderSubmissionState(problem({ status: "PENDING" }), pseudoT).type).toBe("in-progress");
    expect(renderSubmissionState(problem({ status: "IN_PROGRESS" }), pseudoT).type).toBe(
      "in-progress",
    );
    expect(renderSubmissionState(problem({ status: "DELETING" }), pseudoT).type).toBe(
      "in-progress",
    );
  });

  it("Issue #2019: should show in-progress (not solvable) for a held APPROVAL_PENDING deploy", () => {
    const s = renderSubmissionState(problem({ status: "APPROVAL_PENDING" }), pseudoT);
    // Held deploy has no stack — never present it as solvable; reuse the PENDING label.
    expect(s.type).toBe("in-progress");
    expect(s.label).toBe("[quests.status_label.PENDING]");
  });

  it("should show pending type (= 未着手) when flag is not yet submitted", () => {
    const s = renderSubmissionState(
      problem({ status: "COMPLETE", scoring: { kind: "flag", flagSubmitted: false } }),
      pseudoT,
    );
    expect(s.type).toBe("pending");
    expect(s.label).toBe("[quests.submission_unsolved]");
  });

  it("should include points (+Npt) when flag is submitted and scoring.points is known", () => {
    const s = renderSubmissionState(
      problem({ status: "COMPLETE", scoring: { kind: "flag", flagSubmitted: true, points: 100 } }),
      pseudoT,
    );
    expect(s.type).toBe("success");
    expect(s.label).toBe("[quests.submission_cleared_with_points|points=100]");
  });

  it("should fall back to plain cleared label when points is missing", () => {
    const s = renderSubmissionState(
      problem({ status: "COMPLETE", scoring: { kind: "flag", flagSubmitted: true } }),
      pseudoT,
    );
    expect(s.label).toBe("[quests.submission_cleared]");
  });

  it("#2885: should show an untouched multi-flag problem as unsolved", () => {
    const s = renderSubmissionState(
      problem({
        scoring: {
          kind: "multi-flag",
          flags: [
            { id: "a", label: "A", points: 20, solved: false },
            { id: "b", label: "B", points: 30, solved: false },
          ],
        },
      }),
      pseudoT,
    );
    expect(s).toEqual({ type: "pending", label: "[quests.submission_unsolved]" });
  });

  it("#2885: should show solved and total counts for a partial multi-flag problem", () => {
    const s = renderSubmissionState(
      problem({
        scoring: {
          kind: "multi-flag",
          flags: [
            { id: "a", label: "A", points: 20, solved: true },
            { id: "b", label: "B", points: 30, solved: false },
          ],
        },
      }),
      pseudoT,
    );
    expect(s).toEqual({
      type: "info",
      label: "[quests.submission_in_progress_with_count|solved=1,total=2]",
    });
  });

  it("#2885: should show a fully solved multi-flag problem as cleared with total points", () => {
    const s = renderSubmissionState(
      problem({
        scoring: {
          kind: "multi-flag",
          points: 50,
          flags: [
            { id: "a", label: "A", points: 20, solved: true },
            { id: "b", label: "B", points: 30, solved: true },
          ],
        },
      }),
      pseudoT,
    );
    expect(s).toEqual({
      type: "success",
      label: "[quests.submission_cleared_with_points|points=50]",
    });
  });

  it("#2885: should use the plain cleared label when multi-flag total points are absent", () => {
    const s = renderSubmissionState(
      problem({
        scoring: {
          kind: "multi-flag",
          flags: [{ id: "a", label: "A", points: 20, solved: true }],
        },
      }),
      pseudoT,
    );
    expect(s).toEqual({ type: "success", label: "[quests.submission_cleared]" });
  });

  it("#2885: should treat a legacy multi-flag view without flags as unsolved", () => {
    const s = renderSubmissionState(problem({ scoring: { kind: "multi-flag" } }), pseudoT);
    expect(s).toEqual({ type: "pending", label: "[quests.submission_unsolved]" });
  });

  it("should fall through to 'in progress' info for non-flag uptime scoring", () => {
    const s = renderSubmissionState(
      problem({ status: "COMPLETE", scoring: { kind: "uptime" }, score: 60 }),
      pseudoT,
    );
    expect(s.type).toBe("info");
    expect(s.label).toBe("[quests.submission_in_progress]");
  });
});

const flagUnsolved = problem({
  problemId: "ctf-unsolved",
  jobId: "job-1",
  scoring: { kind: "flag", flagSubmitted: false },
});
const flagCleared = problem({
  problemId: "ctf-cleared",
  jobId: "job-2",
  scoring: { kind: "flag", flagSubmitted: true, points: 50 },
});
const battle = problem({
  problemId: "uptime-battle",
  jobId: "job-3",
  scoring: { kind: "uptime" },
});
const uncategorized = problem({ problemId: "legacy", jobId: "job-4", scoring: undefined });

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

beforeEach(() => {
  mockLocale.current = "ja";
  mockIsMock.mockReturnValue(false);
  mockAppConfig.mockReturnValue({ cloudMode: "mock" });
  mockListCatalog.mockReturnValue([]);
  mockNav.mockClear();
  mockFindMeta.mockReset();
  // difficulty badge: 既知 problem は metadata あり、 それ以外は undefined (= badge 無し)。
  // `name` は本物の ProblemCatalogEntry では必須 field なので、 questCardTitle の
  // resolveLocalizedNarrative 経路にも耐える値を入れておく (= problemId と同じ文字列)。
  mockFindMeta.mockImplementation((id: string) =>
    id === "ctf-unsolved" ? { difficulty: 3, name: "ctf-unsolved" } : undefined,
  );
});

afterEach(() => vi.clearAllMocks());

describe("questCardTitle (issue #2189: card must show the display name, not the id)", () => {
  it("should return the catalog display name when metadata is found", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "sqli-demo" ? { name: "スタッフ専用ログイン" } : undefined,
    );
    expect(questCardTitle("sqli-demo", "ja")).toBe("スタッフ専用ログイン");
  });

  it("should fall back to the problem id when no metadata is found", () => {
    mockFindMeta.mockImplementation(() => undefined);
    expect(questCardTitle("unknown-problem", "ja")).toBe("unknown-problem");
  });

  it("should use the i18n.en override for the en locale, not the raw ja name (Quests card / problem detail parity)", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "crypto-battle"
        ? { name: "暗号バトル", i18n: { en: { name: "Cryptography Battle" } } }
        : undefined,
    );
    expect(questCardTitle("crypto-battle", "en")).toBe("Cryptography Battle");
    expect(questCardTitle("crypto-battle", "ja")).toBe("暗号バトル");
  });

  it("should fall back to the ja name for the en locale when no i18n override is declared", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "sqli-demo" ? { name: "スタッフ専用ログイン" } : undefined,
    );
    expect(questCardTitle("sqli-demo", "en")).toBe("スタッフ専用ログイン");
  });
});

describe("QuestsPage", () => {
  it("#2882: should keep all 40 unaligned problems and leave the course problem to /course-tracks", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    const aligned = problem({
      problemId: "course-first",
      jobId: "job-course-first",
      scoring: { kind: "flag", flagSubmitted: false },
    });
    const unaligned = Array.from({ length: 40 }, (_, index) =>
      problem({
        problemId: `legacy-${index + 1}`,
        jobId: `job-legacy-${index + 1}`,
        scoring: { kind: "flag", flagSubmitted: false },
      }),
    );
    mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
    mockTeamView.mockReturnValue({ view: { problems: [aligned, ...unaligned] }, error: null });

    render(<QuestsPage />);

    // 学習ルートそのものは出さない (置き場は /course-tracks)。 一覧が持つのは行き先だけ。
    expect(screen.queryByTestId("course-guidance")).not.toBeInTheDocument();
    expect(screen.queryByTestId("course-recommended")).not.toBeInTheDocument();
    expect(screen.queryByTestId("course-problem-course-first")).not.toBeInTheDocument();
    expect(screen.queryByText("Week 1")).not.toBeInTheDocument();

    // 講座の問題は一覧から外れたままで、 それ以外の 40 問はこれまでどおり全部出る。
    expect(screen.getByText("legacy-1")).toBeInTheDocument();
    expect(screen.getByText("legacy-40")).toBeInTheDocument();
    expect(screen.getAllByText(/quests\.filter_all \(40\)/).length).toBeGreaterThan(0);
  });

  it("should send the participant to /course-tracks for the course learning path", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
    mockTeamView.mockReturnValue({ view: { problems: [] }, error: null });

    render(<QuestsPage />);
    fireEvent.click(screen.getByTestId("course-tracks-link"));

    expect(mockNav).toHaveBeenCalledWith("/course-tracks");
  });

  it("should explain the two local learning paths and open the recommended first problem", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    const aligned = problem({
      problemId: "course-first",
      jobId: "job-course-first",
      scoring: { kind: "flag", flagSubmitted: false },
    });
    mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
    mockTeamView.mockReturnValue({ view: { problems: [aligned] }, error: null });

    render(<QuestsPage />);

    const guidance = screen.getByTestId("local-start-guidance");
    expect(guidance).toHaveTextContent("quests.local_start_course_body");
    expect(guidance).toHaveTextContent("quests.local_start_other_body");
    expect(guidance).toHaveTextContent("Course first");

    fireEvent.click(screen.getByTestId("local-next-problem"));
    expect(mockNav).toHaveBeenCalledWith("/problems/job-course-first");
  });

  /**
   * [#2928] The only course track is a graduate-level cryptography programme, so "new here?
   * start with a course track" pointed a first-time participant at the hardest thing in the
   * catalog. When the platform has pinned an intro drill and the participant has solved
   * nothing, the drill is the primary action and the track drops to the secondary one.
   */
  it("should send a first-time participant to the pinned intro drill, not the course track", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    const intro = problem({
      problemId: "sqli-demo",
      jobId: "job-intro",
      name: "スタッフ専用ログイン",
      recommended: true,
      scoring: { kind: "flag", flagSubmitted: false },
    });
    const aligned = problem({
      problemId: "course-first",
      jobId: "job-course-first",
      scoring: { kind: "flag", flagSubmitted: false },
    });
    mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
    mockTeamView.mockReturnValue({ view: { problems: [aligned, intro] }, error: null });

    render(<QuestsPage />);

    const guidance = screen.getByTestId("local-start-guidance");
    expect(guidance).toHaveTextContent("quests.local_start_intro_body");
    expect(guidance).toHaveTextContent("スタッフ専用ログイン");
    // The course track stays reachable, just not as the headline for a newcomer.
    expect(screen.queryByTestId("local-next-problem")).not.toBeInTheDocument();
    expect(screen.getByTestId("course-tracks-link")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("local-intro-problem"));
    expect(mockNav).toHaveBeenCalledWith("/problems/job-intro");
  });

  /**
   * [#2965] Home と Quests は別のキーでトラックを組み立てている (`track.id` と
   * `courseAlignment.courseId`)。同じ暗号講座がその 2 つで別の id を名乗るため、片方だけ除外
   * すると画面によって案内が食い違う。ここでは Quests 側の id で除外が効くことを見る。
   */
  it("should not headline the excluded graduate cryptography course", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    const aligned = problem({
      problemId: "course-first",
      jobId: "job-course-first",
      scoring: { kind: "flag", flagSubmitted: false },
    });
    mockListCatalog.mockReturnValue([
      alignedCatalogEntry("course-first", "Course first", "advanced-cryptography-program"),
    ]);
    mockTeamView.mockReturnValue({ view: { problems: [aligned] }, error: null });

    render(<QuestsPage />);

    // 既定の「次の 1 問」には出さない。
    expect(screen.queryByTestId("local-next-problem")).not.toBeInTheDocument();
    // 消したわけではないので、講座トラックへの導線は残る。
    expect(screen.getByTestId("course-tracks-link")).toBeInTheDocument();
  });

  it("should return to the course-track guidance once the participant has solved anything", () => {
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    const intro = problem({
      problemId: "sqli-demo",
      jobId: "job-intro",
      name: "スタッフ専用ログイン",
      recommended: true,
      scoring: { kind: "flag", flagSubmitted: true },
    });
    const aligned = problem({
      problemId: "course-first",
      jobId: "job-course-first",
      scoring: { kind: "flag", flagSubmitted: false },
    });
    mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
    mockTeamView.mockReturnValue({ view: { problems: [aligned, intro] }, error: null });

    render(<QuestsPage />);

    const guidance = screen.getByTestId("local-start-guidance");
    expect(guidance).toHaveTextContent("quests.local_start_course_body");
    expect(screen.queryByTestId("local-intro-problem")).not.toBeInTheDocument();
    expect(screen.getByTestId("local-next-problem")).toBeInTheDocument();
  });

  it.each(["mock", "real"] as const)(
    "should not show local start guidance in %s mode",
    (cloudMode) => {
      mockAppConfig.mockReturnValue({ cloudMode });
      mockListCatalog.mockReturnValue([alignedCatalogEntry("course-first", "Course first")]);
      mockTeamView.mockReturnValue({ view: { problems: [] }, error: null });

      render(<QuestsPage />);

      expect(screen.queryByTestId("local-start-guidance")).not.toBeInTheDocument();
    },
  );

  it("should show the problem's display name (not its raw id) on the quest card", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "ctf-unsolved" ? { difficulty: 3, name: "スタッフ専用ログイン" } : undefined,
    );
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("スタッフ専用ログイン")).toBeInTheDocument();
    expect(screen.queryByText("ctf-unsolved")).not.toBeInTheDocument();
  });

  it("should show the English name of a problem that only the event describes", () => {
    mockFindMeta.mockReturnValue(undefined);
    const named = { ...flagUnsolved, name: "体験問題", i18n: { en: { name: "Trial problem" } } };
    mockTeamView.mockReturnValue({ view: { problems: [named] }, error: null });
    mockLocale.current = "en";
    render(<QuestsPage />);
    expect(screen.getByText("Trial problem")).toBeInTheDocument();
    expect(screen.queryByText("体験問題")).not.toBeInTheDocument();
  });

  it("should show a loading spinner while the view is undefined", () => {
    mockTeamView.mockReturnValue({ view: undefined, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("quests.loading_text")).toBeInTheDocument();
  });

  it("should show an error alert (and not the loading spinner)", () => {
    mockTeamView.mockReturnValue({ view: undefined, error: "boom" });
    render(<QuestsPage />);
    expect(screen.getByText("boom")).toBeInTheDocument();
    expect(screen.queryByText("quests.loading_text")).not.toBeInTheDocument();
  });

  it("should not show a spinner in mock mode even without a view", () => {
    mockIsMock.mockReturnValue(true);
    mockTeamView.mockReturnValue({ view: undefined, error: null });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.loading_text")).not.toBeInTheDocument();
    // unsolved も cleared も空 → 両 empty state。
    expect(screen.getByText("quests.empty_unsolved")).toBeInTheDocument();
  });

  it("should split unsolved vs cleared and render category + difficulty badges", () => {
    mockTeamView.mockReturnValue({
      view: { problems: [flagUnsolved, flagCleared, battle, uncategorized] },
      error: null,
    });
    render(<QuestsPage />);
    // unsolved card (challenge badge + difficulty badge)。 Challenge は flagUnsolved と
    // flagCleared の 2 枚に出る (cleared section は collapsed でも DOM 上にある)。
    expect(screen.getByText("ctf-unsolved")).toBeInTheDocument();
    expect(screen.getAllByText("Challenge")).toHaveLength(2);
    expect(screen.getByText(/quests\.difficulty_label/)).toBeInTheDocument();
    // battle category badge + uncategorized badge
    expect(screen.getByText("Battle")).toBeInTheDocument();
    expect(screen.getByText("quests.category_uncategorized")).toBeInTheDocument();
    // counts in the segmented control: all=4, battle=1, challenge=2
    // (SegmentedControl は segment + responsive select の 2 箇所に text を出す)
    expect(screen.getAllByText(/quests\.filter_all \(4\)/).length).toBeGreaterThan(0);
    expect(screen.getAllByText(/quests\.filter_battle \(1\)/).length).toBeGreaterThan(0);
  });

  it("should classify a coordination-only Battle (no scoring.kind, e.g. Cryptography Battle) via the catalog category instead of Uncategorized", () => {
    const coordinationBattle = problem({
      problemId: "crypto-battle",
      jobId: "job-crypto",
      scoring: undefined,
    });
    mockListCatalog.mockReturnValue([
      { ...alignedCatalogEntry("crypto-battle", "Cryptography Battle"), category: "Battle" },
    ]);
    mockFindMeta.mockImplementation((id: string) =>
      id === "crypto-battle" ? { category: "Battle" } : undefined,
    );
    mockTeamView.mockReturnValue({ view: { problems: [coordinationBattle] }, error: null });

    render(<QuestsPage />);

    expect(screen.getByText("Battle")).toBeInTheDocument();
    expect(screen.queryByText("quests.category_uncategorized")).not.toBeInTheDocument();
    expect(screen.getAllByText(/quests\.filter_battle \(1\)/).length).toBeGreaterThan(0);
  });

  /**
   * [TenkaCloudChallenge #402] local play では起動できない問題に印を付ける。カタログからは
   * 消さない (#2926 が学習パスの先を見せるために意図的に含めている) ので、印が無いと開いて
   * 行き止まりに当たるまで分からなかった。
   */
  it("should badge a problem that cannot run locally", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "ctf-unsolved" ? { difficulty: 3, localPlayable: false } : undefined,
    );
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("quests.aws_only_badge")).toBeInTheDocument();
  });

  it("should not badge a problem that can run locally", () => {
    mockFindMeta.mockImplementation((id: string) =>
      id === "ctf-unsolved" ? { difficulty: 3, localPlayable: true } : undefined,
    );
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.aws_only_badge")).not.toBeInTheDocument();
  });

  it("should not badge when localPlayable is unknown (AWS mode cannot see local/)", () => {
    // undefined を false 扱いすると、本番で全問に「AWS 専用」が付く。
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.aws_only_badge")).not.toBeInTheDocument();
  });

  it("should navigate to the problem detail when a card link is followed", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    fireEvent.click(screen.getByText("ctf-unsolved"));
    expect(mockNav).toHaveBeenCalledWith("/problems/job-1");
  });

  it("should filter to a single category via the segmented control", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved, battle] }, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("uptime-battle")).toBeInTheDocument();
    // battle filter を選ぶと challenge の ctf-unsolved が消える (segment button = 先頭要素)。
    fireEvent.click(screen.getAllByText(/quests\.filter_battle \(1\)/)[0]);
    expect(screen.getByText("uptime-battle")).toBeInTheDocument();
    expect(screen.queryByText("ctf-unsolved")).not.toBeInTheDocument();
  });

  it("should search problem titles, descriptions, and tags", () => {
    mockListCatalog.mockReturnValue([
      {
        ...alignedCatalogEntry("ctf-unsolved", "Database Login"),
        shortDescription: "Find the unsafe query",
        tags: ["SQL", "authentication"],
      },
      alignedCatalogEntry("uptime-battle", "Keep It Running"),
    ]);
    mockFindMeta.mockImplementation((id: string) =>
      id === "ctf-unsolved" ? { difficulty: 1, name: "Database Login" } : undefined,
    );
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved, battle] }, error: null });
    render(<QuestsPage />);

    const search = screen.getByLabelText("quests.search_label");
    fireEvent.change(search, { target: { value: "authentication" } });

    expect(screen.getByText("Database Login")).toBeInTheDocument();
    expect(screen.queryByText("uptime-battle")).not.toBeInTheDocument();
  });

  it("should combine difficulty and answer-status filters", () => {
    mockListCatalog.mockReturnValue([
      { ...alignedCatalogEntry("ctf-unsolved", "Unsolved"), difficulty: 3 },
      { ...alignedCatalogEntry("ctf-cleared", "Cleared"), difficulty: 3 },
      { ...alignedCatalogEntry("uptime-battle", "Battle"), difficulty: 4 },
    ]);
    mockTeamView.mockReturnValue({
      view: { problems: [flagUnsolved, flagCleared, battle] },
      error: null,
    });
    render(<QuestsPage />);

    fireEvent.change(screen.getByLabelText("quests.difficulty_filter_label"), {
      target: { value: "3" },
    });
    fireEvent.change(screen.getByLabelText("quests.answer_status_filter_label"), {
      target: { value: "cleared" },
    });

    expect(screen.getByText("ctf-cleared")).toBeInTheDocument();
    expect(screen.queryByText("ctf-unsolved")).not.toBeInTheDocument();
    expect(screen.queryByText("uptime-battle")).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("quests.difficulty_filter_label"), {
      target: { value: "all" },
    });
    expect(screen.getByText("ctf-cleared")).toBeInTheDocument();
  });

  it("should show one explicit empty state when active filters match no problems", () => {
    mockListCatalog.mockReturnValue([alignedCatalogEntry("ctf-unsolved", "Database Login")]);
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);

    fireEvent.change(screen.getByLabelText("quests.search_label"), {
      target: { value: "does-not-exist" },
    });

    expect(screen.getByText("quests.filter_empty_header")).toBeInTheDocument();
    expect(screen.getByText("quests.filter_empty_body")).toBeInTheDocument();
    expect(screen.queryByText("quests.empty_unsolved")).not.toBeInTheDocument();
  });

  it("should show the empty-cleared box when there are no cleared problems", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("quests.empty_cleared")).toBeInTheDocument();
  });

  it("should render a cleared problem in the cleared section", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagCleared] }, error: null });
    render(<QuestsPage />);
    // 未解決は空。
    expect(screen.getByText("quests.empty_unsolved")).toBeInTheDocument();
    // 解決済 section に cleared card。
    expect(screen.getByText("ctf-cleared")).toBeInTheDocument();
  });

  it("#2885: should move only a fully solved multi-flag problem to the cleared section", () => {
    const partial = problem({
      problemId: "multi-partial",
      jobId: "job-multi-partial",
      scoring: {
        kind: "multi-flag",
        flags: [
          { id: "a", label: "A", points: 20, solved: true },
          { id: "b", label: "B", points: 30, solved: false },
        ],
      },
    });
    const complete = problem({
      problemId: "multi-complete",
      jobId: "job-multi-complete",
      scoring: {
        kind: "multi-flag",
        points: 50,
        flags: [
          { id: "a", label: "A", points: 20, solved: true },
          { id: "b", label: "B", points: 30, solved: true },
        ],
      },
    });
    const legacyWithoutFlags = problem({
      problemId: "multi-legacy",
      jobId: "job-multi-legacy",
      scoring: { kind: "multi-flag" },
    });
    mockTeamView.mockReturnValue({
      view: { problems: [partial, complete, legacyWithoutFlags] },
      error: null,
    });

    render(<QuestsPage />);

    expect(screen.queryByText("quests.empty_unsolved")).not.toBeInTheDocument();
    expect(screen.getByText("multi-partial")).toBeInTheDocument();
    expect(screen.getByText("multi-complete")).toBeInTheDocument();
    expect(screen.getByText("multi-legacy")).toBeInTheDocument();
    expect(screen.getByText(/quests\.submission_in_progress_with_count/)).toBeInTheDocument();
    expect(screen.getByText(/quests\.submission_cleared_with_points/)).toBeInTheDocument();
  });

  // Local play's fixed intro drill (sqli-demo): the backend
  // pins it first in `view.problems` and flags it `recommended: true`; the portal's
  // only job is to render the "start here" badge on that card.
  it("should show a start-here badge on the recommended intro drill", () => {
    const introDrill = problem({
      problemId: "sqli-demo",
      jobId: "job-sqli",
      scoring: { kind: "flag", flagSubmitted: false },
      recommended: true,
    });
    mockTeamView.mockReturnValue({ view: { problems: [introDrill] }, error: null });
    render(<QuestsPage />);
    expect(screen.getByText("quests.recommended_start_here")).toBeInTheDocument();
  });

  it("should not show the start-here badge on a problem without the recommended flag", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved] }, error: null });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.recommended_start_here")).not.toBeInTheDocument();
  });
});

// ── Issue #2283: Progression Gate の badge / 解放条件表示 ─────────────────────
const gateProgression = (over: Record<string, unknown> = {}) => ({
  gateProblemId: "uptime-battle",
  gateCompleted: false,
  policy: "required",
  completionBonus: 100,
  lockedProblemIds: ["ctf-unsolved"],
  ...over,
});

describe("QuestsPage Progression Gate (Issue #2283)", () => {
  it("should show a locked badge and the unlock condition on a locked card (still visible)", () => {
    mockTeamView.mockReturnValue({
      view: { problems: [flagUnsolved, battle], progression: gateProgression() },
      error: null,
    });
    render(<QuestsPage />);
    // locked card は隠さない
    expect(screen.getByText("ctf-unsolved")).toBeInTheDocument();
    expect(screen.getByText("quests.locked_badge")).toBeInTheDocument();
    // gate 問題の name は view に無い → problemId に fall back
    expect(
      screen.getByText('quests.locked_unlock_condition|{"gateName":"uptime-battle"}'),
    ).toBeInTheDocument();
  });

  it("should resolve the gate display name for the unlock condition when the view carries it", () => {
    const namedGate = problem({
      problemId: "uptime-battle",
      jobId: "job-3",
      name: "Hello World Battle",
      scoring: { kind: "uptime" },
    });
    mockTeamView.mockReturnValue({
      view: { problems: [flagUnsolved, namedGate], progression: gateProgression() },
      error: null,
    });
    render(<QuestsPage />);
    expect(
      screen.getByText('quests.locked_unlock_condition|{"gateName":"Hello World Battle"}'),
    ).toBeInTheDocument();
  });

  it("should show the start-here badge and the completion bonus on the incomplete gate card", () => {
    mockTeamView.mockReturnValue({
      view: { problems: [flagUnsolved, battle], progression: gateProgression() },
      error: null,
    });
    render(<QuestsPage />);
    expect(screen.getByText("quests.gate_start_here")).toBeInTheDocument();
    expect(screen.getByText('quests.gate_completion_bonus|{"points":100}')).toBeInTheDocument();
  });

  it("should omit the completion-bonus badge when the bonus is 0", () => {
    mockTeamView.mockReturnValue({
      view: {
        problems: [flagUnsolved, battle],
        progression: gateProgression({ completionBonus: 0 }),
      },
      error: null,
    });
    render(<QuestsPage />);
    expect(screen.getByText("quests.gate_start_here")).toBeInTheDocument();
    expect(screen.queryByText(/quests\.gate_completion_bonus/)).not.toBeInTheDocument();
  });

  it("should show the bonus badge but no unlock promise for a policy-off team (Issue #2283)", () => {
    // policy "off" の team は lockedProblemIds が空 → 「最初にここから (完了で解放)」は虚偽なので
    // 出さない。 完了 bonus は locked の有無と無関係に付与されるため badge は残す。
    mockTeamView.mockReturnValue({
      view: {
        problems: [flagUnsolved, battle],
        progression: gateProgression({ policy: "off", lockedProblemIds: [] }),
      },
      error: null,
    });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.gate_start_here")).not.toBeInTheDocument();
    expect(screen.queryByText("quests.locked_badge")).not.toBeInTheDocument();
    expect(screen.getByText('quests.gate_completion_bonus|{"points":100}')).toBeInTheDocument();
  });

  it("should drop all gate badges once the gate is completed (locked list emptied)", () => {
    mockTeamView.mockReturnValue({
      view: {
        problems: [flagUnsolved, battle],
        progression: gateProgression({ gateCompleted: true, lockedProblemIds: [] }),
      },
      error: null,
    });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.gate_start_here")).not.toBeInTheDocument();
    expect(screen.queryByText("quests.locked_badge")).not.toBeInTheDocument();
    expect(screen.queryByText(/quests\.locked_unlock_condition/)).not.toBeInTheDocument();
    expect(screen.queryByText(/quests\.gate_completion_bonus/)).not.toBeInTheDocument();
  });

  it("should render no gate UI at all without progression (= feature flag OFF / no gate config)", () => {
    mockTeamView.mockReturnValue({ view: { problems: [flagUnsolved, battle] }, error: null });
    render(<QuestsPage />);
    expect(screen.queryByText("quests.gate_start_here")).not.toBeInTheDocument();
    expect(screen.queryByText("quests.locked_badge")).not.toBeInTheDocument();
  });
});

describe("QuestsPage draft visibility toggle", () => {
  function catalogEntry(id: string, status: "ready" | "draft"): ProblemCatalogEntry {
    return {
      id,
      name: id,
      category: "Challenge",
      status,
      visibility: "public",
      difficulty: 1,
      estimatedDuration: "20 min",
      shortDescription: "s",
      learningGoals: [],
      tags: [],
      endpoints: [],
      phases: [],
      disruptions: [],
      runtime: { provider: "docker", engine: "compose" },
    };
  }

  function deployed(problemId: string): ParticipantProblemView {
    return problem({
      problemId,
      jobId: `job-${problemId}`,
      scoring: { kind: "flag", flagSubmitted: false },
    });
  }

  beforeEach(() => {
    localStorage.clear();
    // draft を隠す規則は local play (一覧 = catalog 全件) だけで成立する。
    mockAppConfig.mockReturnValue({ cloudMode: "local" });
    mockListCatalog.mockReturnValue([
      catalogEntry("draft-quest", "draft"),
      catalogEntry("ready-quest", "ready"),
    ]);
    mockTeamView.mockReturnValue({
      view: { problems: [deployed("draft-quest"), deployed("ready-quest")] },
      error: null,
    });
  });

  afterEach(() => {
    localStorage.clear();
  });

  it("should hide an untouched draft by default and count it in the hint", () => {
    render(<QuestsPage />);

    expect(screen.queryByText("draft-quest")).not.toBeInTheDocument();
    expect(screen.getByText("ready-quest")).toBeInTheDocument();
    expect(screen.getByText('quests.drafts_hidden_hint|{"count":1}')).toBeInTheDocument();
  });

  it("should reveal drafts with a badge when toggled, and persist the choice", () => {
    render(<QuestsPage />);

    fireEvent.click(screen.getByRole("checkbox"));

    expect(screen.getByText("draft-quest")).toBeInTheDocument();
    expect(screen.getByText("quests.draft_badge")).toBeInTheDocument();
    expect(screen.queryByText('quests.drafts_hidden_hint|{"count":1}')).not.toBeInTheDocument();
    expect(localStorage.getItem("tenkacloud.showDraftProblems")).toBe("true");

    // もう一度 off にすると隠れて、好みも戻る。
    fireEvent.click(screen.getByRole("checkbox"));
    expect(screen.queryByText("draft-quest")).not.toBeInTheDocument();
    expect(localStorage.getItem("tenkacloud.showDraftProblems")).toBe("false");
  });

  it("should keep a draft the participant is amid, marked with the badge, even while hidden", () => {
    mockTeamView.mockReturnValue({
      view: {
        problems: [
          problem({
            problemId: "draft-quest",
            jobId: "job-draft-quest",
            scoring: { kind: "flag", flagSubmitted: false },
            lifecycle: { status: "running", runtimeKind: "docker" },
          }),
          deployed("ready-quest"),
        ],
      },
      error: null,
    });

    render(<QuestsPage />);

    expect(screen.getByText("draft-quest")).toBeInTheDocument();
    expect(screen.getByText("quests.draft_badge")).toBeInTheDocument();
    expect(screen.queryByText(/drafts_hidden_hint/)).not.toBeInTheDocument();
  });

  it.each(["real", "mock"] as const)(
    "should keep an operator-deployed draft and drop the dev toggle in %s mode",
    (cloudMode) => {
      // cloud mode の一覧は運営が deploy した分だけ。catalog が draft でも隠さないし、
      // 何も隠れない以上 toggle も出さない。
      mockAppConfig.mockReturnValue({ cloudMode });

      render(<QuestsPage />);

      expect(screen.getByText("draft-quest")).toBeInTheDocument();
      expect(screen.getByText("ready-quest")).toBeInTheDocument();
      expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
      expect(screen.queryByText(/drafts_hidden_hint/)).not.toBeInTheDocument();
    },
  );
});

it("shows runtime authors on participant cards with no bundled metadata", () => {
  mockTeamView.mockReturnValue({
    view: {
      problems: [
        problem({
          authors: [
            { name: "実行時作者", profileUrl: "https://example.com/profile" },
            { name: "共同作者" },
          ],
        }),
      ],
    },
    error: null,
  });
  render(<QuestsPage />);
  expect(screen.getByRole("link", { name: "実行時作者" })).toHaveAttribute(
    "href",
    "https://example.com/profile",
  );
  expect(screen.getByText(/共同作者/)).toBeInTheDocument();
});

it("keeps an uncredited runtime snapshot uncredited even with newer bundled authors", () => {
  mockAppConfig.mockReturnValue({ cloudMode: "real", problemAuthorsSource: "runtime" });
  mockListCatalog.mockReturnValue([
    { ...alignedCatalogEntry("hello-world", "Hello"), authors: [{ name: "後から追加された作者" }] },
  ]);
  mockTeamView.mockReturnValue({ view: { problems: [problem({})] }, error: null });
  render(<QuestsPage />);
  expect(screen.queryByText("後から追加された作者")).not.toBeInTheDocument();
});

it("uses the matching catalog credit for legacy AWS cards and ignores other authors", () => {
  mockAppConfig.mockReturnValue({ cloudMode: "real" });
  mockListCatalog.mockReturnValue([
    { ...alignedCatalogEntry("another", "Other"), authors: [{ name: "別問題の作者" }] },
    { ...alignedCatalogEntry("hello-world", "Hello"), authors: [{ name: "AWS問題の作者" }] },
  ]);
  mockTeamView.mockReturnValue({ view: { problems: [problem({})] }, error: null });
  render(<QuestsPage />);
  expect(screen.getByText(/AWS問題の作者/)).toBeInTheDocument();
  expect(screen.queryByText(/別問題の作者/)).not.toBeInTheDocument();
});

it("integrates browser games into the existing filtered cards without replacing its catalog", () => {
  mockAppConfig.mockReturnValue({ mode: "dev-mock", cloudMode: "mock" });
  mockIsMock.mockReturnValue(true);
  mockTeamView.mockReturnValue({
    view: {
      problems: [
        problem({
          jobId: "job-existing",
          problemId: "existing-event",
          name: "Existing event problem",
        }),
      ],
    },
    error: null,
  });
  render(<QuestsPage />);
  expect(screen.getByRole("heading", { name: "foundation_games.page_title" })).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "ai_problem_author.title" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "ai_problem_author.copy" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "ai_problem_author.manual" })).toHaveAttribute(
    "href",
    "https://tenkacloud.com/docs/manual/problem-author/",
  );
  expect(screen.queryByTestId("foundation-games")).not.toBeInTheDocument();
  expect(screen.queryByTestId("practice-catalog")).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "情報漏洩を止める1問" })).toHaveAttribute(
    "href",
    "/stop-the-leak/?lang=ja",
  );
  expect(screen.getByRole("link", { name: "メールの間違いさがし。" })).toHaveAttribute(
    "href",
    "/mail-detective/?lang=ja",
  );
  expect(screen.getByRole("link", { name: "APIの番人（Cloud Master）" })).toHaveAttribute(
    "href",
    "/cloud-master/?lang=ja",
  );
  expect(screen.getByRole("link", { name: "冷蔵庫をハッキングから守れ！" })).toHaveAttribute(
    "href",
    "/keep-it-cold/?lang=ja",
  );
  expect(screen.getByRole("link", { name: "資金追跡ラボ" })).toHaveAttribute(
    "href",
    "/trace-lab/?lang=ja",
  );
  expect(
    screen.getByRole("heading", { name: "foundation_games.competition_title" }),
  ).toBeInTheDocument();
  expect(screen.getByText("foundation_games.competition_description")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Existing event problem" })).toBeInTheDocument();
  expect(screen.getAllByText(/quests\.filter_all \(6\)/).length).toBeGreaterThan(0);
  fireEvent.change(screen.getByLabelText("quests.search_label"), { target: { value: "email" } });
  expect(screen.getByRole("link", { name: "メールの間違いさがし。" })).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "APIの番人（Cloud Master）" })).not.toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Existing event problem" })).not.toBeInTheDocument();
  expect(
    screen.queryByRole("link", { name: "冷蔵庫をハッキングから守れ！" }),
  ).not.toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("quests.search_label"), {
    target: { value: "Existing event" },
  });
  expect(screen.getByRole("link", { name: "Existing event problem" })).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "メールの間違いさがし。" })).not.toBeInTheDocument();
});

it("keeps the real event heading and catalog without the public game/demo sections", () => {
  mockAppConfig.mockReturnValue({ mode: "backend", cloudMode: "real" });
  mockTeamView.mockReturnValue({
    view: {
      problems: [
        problem({
          jobId: "job-real",
          problemId: "real-event",
          name: "Invited competition problem",
        }),
      ],
    },
    error: null,
  });
  render(<QuestsPage />);
  expect(
    screen.queryByRole("heading", { name: "ai_problem_author.title" }),
  ).not.toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "quests.header" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Invited competition problem" })).toBeInTheDocument();
  expect(screen.queryByTestId("foundation-games")).not.toBeInTheDocument();
  expect(screen.queryByText("foundation_games.competition_title")).not.toBeInTheDocument();
});

it.each([
  ["ja", "social-practice"],
  ["en", "cloud-practice"],
  ["en", "web-practice"],
])("keeps %s legacy return #%s in the unified list and cleans up its listener", (lang, anchor) => {
  const previous = window.location.href;
  const descriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollIntoView");
  const scrolled: string[] = [];
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
    configurable: true,
    value: function (this: HTMLElement) {
      scrolled.push(this.id);
    },
  });
  const add = vi.spyOn(window, "addEventListener"),
    remove = vi.spyOn(window, "removeEventListener");
  window.history.replaceState(null, "", `/portal-demo/problems?lang=${lang}#${anchor}`);
  mockAppConfig.mockReturnValue({ mode: "dev-mock", cloudMode: "mock" });
  mockTeamView.mockReturnValue({
    view: { problems: [problem({ jobId: "retained-job", name: "Retained problem" })] },
    error: null,
  });
  const rendered = render(<QuestsPage />);
  try {
    expect(mockSetLocale).toHaveBeenCalledWith(lang);
    expect(scrolled).toEqual(["competition-problems"]);
    expect(screen.getByRole("link", { name: "Retained problem" })).toBeInTheDocument();
    window.history.replaceState(null, "", "/portal-demo/problems#unrelated");
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    expect(scrolled).toHaveLength(1);
    window.history.replaceState(null, "", `/portal-demo/problems#${anchor}`);
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    expect(scrolled).toEqual(["competition-problems", "competition-problems"]);
    const handler = add.mock.calls.find(([name]) => name === "hashchange")?.[1];
    expect(handler).toBeTypeOf("function");
    rendered.unmount();
    expect(remove).toHaveBeenCalledWith("hashchange", handler);
  } finally {
    rendered.unmount();
    add.mockRestore();
    remove.mockRestore();
    if (descriptor) Object.defineProperty(HTMLElement.prototype, "scrollIntoView", descriptor);
    else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
    window.history.replaceState(null, "", previous);
  }
});

it("does not adopt an unsupported list URL language", () => {
  const previous = window.location.href;
  window.history.replaceState(null, "", "/portal-demo/problems?lang=unsupported");
  mockAppConfig.mockReturnValue({ mode: "dev-mock", cloudMode: "mock" });
  mockTeamView.mockReturnValue({ view: { problems: [] }, error: null });
  const rendered = render(<QuestsPage />);
  try {
    expect(mockSetLocale).not.toHaveBeenCalled();
    expect(screen.getByRole("link", { name: "メールの間違いさがし。" })).toBeInTheDocument();
  } finally {
    rendered.unmount();
    window.history.replaceState(null, "", previous);
  }
});

it("does not apply public-list URL language or browser entries to a real event", () => {
  const previous = window.location.href;
  window.history.replaceState(null, "", "/problems?lang=en#cloud-practice");
  mockAppConfig.mockReturnValue({ mode: "backend", cloudMode: "real" });
  mockTeamView.mockReturnValue({
    view: { problems: [problem({ name: "Invited event" })] },
    error: null,
  });
  const rendered = render(<QuestsPage />);
  try {
    expect(mockSetLocale).not.toHaveBeenCalled();
    expect(screen.queryByRole("link", { name: "メールの間違いさがし。" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Invited event" })).toBeInTheDocument();
  } finally {
    rendered.unmount();
    window.history.replaceState(null, "", previous);
  }
});
