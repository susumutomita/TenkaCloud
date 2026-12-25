import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppConfig } from "../../src/config";
import type { ProblemDetail } from "../../src/data/problems";

/**
 * ProblemDetailPage: catalog から problem を引き、 overview / description / learning goals /
 * endpoints / tags を描画する。
 * problemId 欠落の redirect / not-found / Battle+ready vs Challenge+draft の badge 分岐を pin する。
 * react-router / useT / findProblem を mock。
 */
const { mockParams, mockNav, mockFind, mockLocale } = vi.hoisted(() => ({
  mockLocale: vi.fn(),
  mockParams: vi.fn(),
  mockNav: vi.fn(),
  mockFind: vi.fn(),
}));

vi.mock("react-router", () => ({
  useParams: () => mockParams(),
  useNavigate: () => mockNav,
  Navigate: ({ to }: { to: string }) => <div data-testid="navigate" data-to={to} />,
}));
vi.mock("../../src/i18n", () => ({
  useI18n: mockLocale,
  useT: () => (k: string, p?: Readonly<Record<string, string | number>>) =>
    p ? `${k}|${JSON.stringify(p)}` : k,
}));
vi.mock("../../src/data/problems", () => ({ findProblem: mockFind }));

const { ProblemDetailPage } = await import("../../src/pages/ProblemDetail");

const config = { mode: "demo" } as AppConfig;
const problem = (over: Partial<ProblemDetail> = {}): ProblemDetail =>
  ({
    id: "p1",
    name: "SQLi Battle",
    category: "Battle",
    status: "ready",
    shortDescription: "short summary",
    difficulty: 3,
    estimatedDuration: "45m",
    tags: ["web", "sqli"],
    description: "long\ndescription",
    exposedPorts: [{ name: "web", port: 8080 }],
    learningGoals: ["goal-a", "goal-b"],
    costEstimate: {
      alwaysOnResources: [
        {
          logicalId: "AppLoadBalancer",
          resourceType: "AWS::ElasticLoadBalancingV2::LoadBalancer",
          riskLevel: "medium",
        },
      ],
      unclassifiedResourceTypes: [],
      resourceTypes: ["AWS::ElasticLoadBalancingV2::LoadBalancer"],
    },
    ...over,
  }) as ProblemDetail;
const renderPage = () => render(<ProblemDetailPage config={config} />);

beforeEach(() => {
  mockLocale.mockReturnValue({ locale: "ja" });
  mockParams.mockReturnValue({ problemId: "p1" });
  mockNav.mockClear();
  mockFind.mockReturnValue(problem());
});
afterEach(() => vi.clearAllMocks());

describe("ProblemDetailPage", () => {
  it("switches existing English detail text and preserves missing-field Japanese fallbacks", () => {
    mockFind.mockReturnValue(
      problem({
        name: "日本語",
        description: "日本語の本文",
        i18n: { en: { name: "English detail", description: "English body" } },
      }),
    );
    const { rerender } = render(<ProblemDetailPage config={config} />);
    expect(screen.getByText("日本語の本文")).toBeInTheDocument();
    mockLocale.mockReturnValue({ locale: "en" });
    rerender(<ProblemDetailPage config={config} />);
    expect(screen.getByText("English detail")).toBeInTheDocument();
    expect(screen.getByText("English body")).toBeInTheDocument();
    expect(screen.getByText("short summary")).toBeInTheDocument();
    mockLocale.mockReturnValue({ locale: "ja" });
    rerender(<ProblemDetailPage config={config} />);
    expect(screen.getByText("日本語の本文")).toBeInTheDocument();
  });
  it("should redirect to the problem list when no problemId is in the URL", () => {
    mockParams.mockReturnValue({});
    renderPage();
    expect(screen.getByTestId("navigate")).toHaveAttribute("data-to", "/problems");
  });

  it("should show a not-found view and route back when the problem is unknown", () => {
    mockParams.mockReturnValue({ problemId: "ghost" });
    mockFind.mockReturnValue(undefined);
    renderPage();
    expect(screen.getByText("problem_detail.not_found_header")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "problem_detail.back_to_list" }));
    expect(mockNav).toHaveBeenCalledWith("/problems");
  });

  it("should render the full detail for a Battle/ready problem", () => {
    renderPage();
    expect(screen.getByText("SQLi Battle")).toBeInTheDocument();
    expect(screen.getByText("short summary")).toBeInTheDocument();
    expect(screen.getByText("Battle")).toBeInTheDocument(); // category badge (red branch)
    expect(screen.getByText("ready")).toBeInTheDocument(); // status badge (green branch)
    expect(screen.getByText("problem_detail.difficulty_3")).toBeInTheDocument();
    expect(screen.getByText("45m")).toBeInTheDocument();
    expect(screen.getByText("goal-a")).toBeInTheDocument();
    expect(screen.getByText("goal-b")).toBeInTheDocument();
    expect(screen.getByText("problem_detail.section_cost")).toBeInTheDocument();
    expect(screen.getByText(/problem_cost.always_on_count/)).toBeInTheDocument();
    expect(screen.getAllByText(/AWS::ElasticLoadBalancingV2::LoadBalancer/).length).toBeGreaterThan(
      0,
    );
    expect(screen.getByText(/web \(port 8080\)/)).toBeInTheDocument();
    expect(screen.getByText("sqli")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "problem_detail.back_short" }));
    expect(mockNav).toHaveBeenCalledWith("/problems");
  });

  it("should render the description as markdown (heading + code + same-origin image)", () => {
    // Issue #1700: description は web-kit <Markdown> 経由で marked + DOMPurify 描画される。
    // privacy hardening (#1929 follow-up): 外部画像は除去され、 同一オリジン/相対のみ残る。
    mockFind.mockReturnValue(
      problem({
        description: "## 手順\n\n```\ncfn deploy\n```\n\n![diagram](/assets/d.png)",
      }),
    );
    const { container } = renderPage();
    // markdown 由来の見出し (Cloudscape section の <Header variant="h2"> と別物)
    expect(screen.getByText("手順").tagName).toBe("H2");
    expect(container.querySelector("pre code")?.textContent).toContain("cfn deploy");
    expect(container.querySelector('img[src="/assets/d.png"]')).not.toBeNull();
  });

  it("should sanitize a malicious <script> in the description", () => {
    mockFind.mockReturnValue(problem({ description: "<script>alert(1)</script>safe" }));
    const { container } = renderPage();
    expect(container.querySelector("script")).toBeNull();
    expect(container.textContent).toContain("safe");
  });

  it("should render the alternate badge branches for a Challenge/draft problem", () => {
    mockFind.mockReturnValue(problem({ category: "Challenge", status: "draft" }));
    renderPage();
    expect(screen.getByText("Challenge")).toBeInTheDocument(); // blue branch
    expect(screen.getByText("draft")).toBeInTheDocument(); // blue branch
  });
});

it("shows explicit author credits on the admin detail", () => {
  mockFind.mockReturnValue(
    problem({
      authors: [
        { name: "問題作者", profileUrl: "https://example.com/profile" },
        { name: "共同作者" },
      ],
    }),
  );
  renderPage();
  expect(screen.getByRole("link", { name: "問題作者" })).toHaveAttribute(
    "href",
    "https://example.com/profile",
  );
  expect(screen.getByText(/共同作者/)).toBeInTheDocument();
});
