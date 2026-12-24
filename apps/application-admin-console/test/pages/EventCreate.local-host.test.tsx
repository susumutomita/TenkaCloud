import createWrapper from "@cloudscape-design/components/test-utils/dom";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppConfig } from "../../src/config";
import type { ProblemSummary } from "../../src/data/problems";
import { problemPicker } from "../utils/problem-picker";

/**
 * Issue #3226: the normal event-creation page on the local competition host. The host's own
 * catalog decides which problems are selectable, no AWS account or competitor-account data is
 * requested, teams carry only their slug, and preparation leaves Docker environments stopped.
 */
const mocks = vi.hoisted(() => ({
  locale: "ja" as "ja" | "en",
  useApiClient: vi.fn(),
  navigate: vi.fn(),
  createEvent: vi.fn(),
  bulkDeployEvent: vi.fn(),
  listProblemSummaries: vi.fn(),
}));

vi.mock("../../src/api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/api/client")>();
  return { ...actual, useApiClient: mocks.useApiClient };
});
vi.mock("react-router", () => ({ useNavigate: () => mocks.navigate }));
vi.mock("../../src/api/events-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/api/events-client")>();
  return {
    ...actual,
    createEvent: mocks.createEvent,
    bulkDeployEvent: mocks.bulkDeployEvent,
  };
});
vi.mock("../../src/data/problems", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/data/problems")>();
  return { ...actual, listProblemSummaries: mocks.listProblemSummaries };
});
vi.mock("../../src/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/i18n")>();
  return { ...actual, useT: () => (key: string) => key, useI18n: () => ({ locale: mocks.locale }) };
});

const { EventCreatePage } = await import("../../src/pages/EventCreate");

const config: AppConfig = {
  cognitoDomain: "http://127.0.0.1:5174/api/host",
  cognitoClientId: "local-host",
  redirectUri: "http://127.0.0.1:5174/callback",
  scope: "",
  tenantId: "local-host",
  tenantName: "Local competition",
  apiBaseUrl: "http://127.0.0.1:5174/api",
  samlIdpDirectory: {},
  participantPortalUrl: "http://127.0.0.1:5175",
  mode: "local-host",
};

function problem(id: string, provider: string, engine: string): ProblemSummary {
  return {
    id,
    name: id,
    category: "Challenge",
    status: "ready",
    shortDescription: id,
    difficulty: 1,
    estimatedDuration: "30m",
    tags: [],
    runtime: { provider, engine },
  };
}

const get = vi.fn();
beforeEach(() => {
  mocks.locale = "ja";
  get.mockReset().mockResolvedValue({ items: [{ problemId: "sqli-demo" }] });
  mocks.useApiClient.mockReturnValue({ get, post: vi.fn(), tenantAccess: undefined });
  mocks.createEvent.mockResolvedValue({
    eventId: "01HZX0K3M3K9ZQHB3MRQHBA1B2",
    teams: [{ teamId: "t1", internalSlug: "team-1", teamLoginKey: "KEY" }],
  });
  mocks.bulkDeployEvent.mockResolvedValue({ enqueued: 1, skipped: 0 });
  mocks.listProblemSummaries.mockReturnValue([
    problem("sqli-demo", "docker", "compose"),
    problem("cloud-only", "aws", "cloudformation"),
  ]);
});
afterEach(() => vi.clearAllMocks());

const multiselect = (container: HTMLElement) => problemPicker(container);

describe("EventCreatePage on the local competition host", () => {
  it.each([
    { mode: "local-host" as const, expected: 1 },
    { mode: "cloud-host" as const, expected: 3 },
    { mode: undefined, expected: 3 },
  ])(
    "starts $mode with $expected teams and retains an explicit count",
    async ({ mode, expected }) => {
      const pageConfig = { ...config, mode };
      const { container, rerender } = render(<EventCreatePage config={pageConfig} />);
      const count = createWrapper(container).findAllInputs()[1]?.findNativeInput().getElement();
      expect(count).toHaveValue(expected);
      expect(
        createWrapper(container)
          .findAllInputs()
          .filter((input) => /^team-\d+$/u.test(input.findNativeInput().getElement().value)),
      ).toHaveLength(expected);
      createWrapper(container).findAllInputs()[1]?.setInputValue("2");
      rerender(<EventCreatePage config={{ ...pageConfig }} />);
      expect(count).toHaveValue(2);
      expect(
        createWrapper(container)
          .findAllInputs()
          .filter((input) => /^team-\d+$/u.test(input.findNativeInput().getElement().value)),
      ).toHaveLength(2);
    },
  );

  it.each(["local-host", "cloud-host"] as const)(
    "updates selected text in %s while retaining filtered selections and regions",
    async (mode) => {
      const translated = {
        ...problem("cloud-only", "aws", "cloudformation"),
        name: "日本語の問題",
        shortDescription: "日本語の説明",
        i18n: { en: { name: "English problem", shortDescription: "English description" } },
      };
      mocks.listProblemSummaries.mockReturnValue([translated]);
      get.mockResolvedValue({ items: [{ problemId: "cloud-only" }] });
      const pageConfig = { ...config, mode, supportedProblemIds: ["cloud-only"] };
      const { container, rerender } = render(<EventCreatePage config={pageConfig} />);
      if (mode === "local-host")
        await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
      const picker = multiselect(container);

      picker?.toggleProblem("cloud-only");

      const selection = () => picker?.findTokens()[0]?.getElement().textContent;
      expect(selection()).toContain("日本語の問題");
      const region = createWrapper(container).findSelect(
        '[data-testid="problem-region-cloud-only"]',
      );
      if (mode === "cloud-host") {
        region?.openDropdown();
        region?.selectOptionByValue("us-east-1", { expandToViewport: true });
        expect(region?.findTrigger().getElement().textContent).toContain("us-east-1");
      }
      createWrapper(container)
        .findInput('[data-testid="problem-filter-search"]')
        ?.setInputValue("no match");
      mocks.locale = "en";
      rerender(<EventCreatePage config={pageConfig} />);
      expect(selection()).toContain("English problem");
      expect(selection()).toContain("English description");
      expect(selection()).not.toContain("日本語の問題");
      if (mode === "cloud-host") {
        expect(region?.findTrigger().getElement().textContent).toContain("us-east-1");
        expect(
          createWrapper(container)
            .findTable('[data-testid="selected-problem-settings"]')
            ?.getElement().textContent,
        ).toContain("English problem");
      }
      mocks.locale = "ja";
      rerender(<EventCreatePage config={pageConfig} />);
      expect(selection()).toContain("日本語の問題");
      expect(picker?.findTokens()).toHaveLength(1);
      // A refreshed catalog may no longer include an earlier selection. Keep its
      // last authored label and the operator's region instead of dropping state.
      mocks.listProblemSummaries.mockReturnValue([]);
      mocks.locale = "en";
      rerender(<EventCreatePage config={pageConfig} />);
      expect(selection()).toContain("日本語の問題");
      expect(picker?.findTokens()).toHaveLength(1);
      if (mode === "cloud-host") {
        expect(region?.findTrigger().getElement().textContent).toContain("us-east-1");
        expect(
          createWrapper(container)
            .findTable('[data-testid="selected-problem-settings"]')
            ?.getElement().textContent,
        ).toContain("日本語の問題");
      }
    },
  );

  it("creates a slug-only event from a host-supported problem and deploys it", async () => {
    const { container } = render(<EventCreatePage config={config} />);
    expect(screen.queryByText("local_host.create_header")).toBeNull();
    expect(screen.queryByText("local_host.create_body")).toBeNull();
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    // No AWS competitor accounts are requested on the local host.
    expect(get).not.toHaveBeenCalledWith("admin/competitor-accounts");
    expect(screen.queryByText("event_create.col_aws_account")).toBeNull();
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[1]?.setInputValue("1");
    wrapper.findAllInputs()[0]?.setInputValue("Local Cup");
    const picker = multiselect(container);

    await waitFor(() => {
      const options = picker?.findOptions() ?? [];
      const unsupported = options.find((option) =>
        option.getElement().textContent?.includes("cloud-only"),
      );
      expect(unsupported?.getElement().textContent).toContain("local_host.problem_unsupported_tag");
    });
    picker?.toggleProblem("sqli-demo");
    // No region or cloud cost columns for a local environment.
    expect(screen.queryByText("event_create.col_region")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "event_create.submit" }));
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalled());
    expect(mocks.createEvent.mock.calls[0]?.[1].scoringAuthority).toBeUndefined();
    expect(mocks.createEvent.mock.calls[0]?.[1].teams).toEqual([{ internalSlug: "team-1" }]);
    fireEvent.click(await screen.findByTestId("deploy-prompt-now"));
    await waitFor(() => expect(mocks.bulkDeployEvent).toHaveBeenCalled());
    expect(mocks.navigate).toHaveBeenCalledWith("/events/01HZX0K3M3K9ZQHB3MRQHBA1B2");
  });

  it("explicitly creates a CTFd-scored event while the default remains native", async () => {
    const { container } = render(<EventCreatePage config={config} />);
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[1]?.setInputValue("1");
    wrapper.findAllInputs()[0]?.setInputValue("CTFd Cup");
    multiselect(container)?.toggleProblem("sqli-demo");
    expect(
      createWrapper(container)
        .findExpandableSection('[data-testid="advanced-scoring"]')
        ?.findExpandedContent(),
    ).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "event_create.advanced_scoring" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "local_host.ctfd_scoring" }));
    fireEvent.click(screen.getByRole("button", { name: "event_create.submit" }));
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalled());
    expect(mocks.createEvent.mock.calls[0]?.[1].scoringAuthority).toBe("ctfd");
  });

  it("creates divisions only once every condition of the comparison is set (#3591)", async () => {
    get.mockResolvedValue({
      items: [
        { problemId: "sqli-demo", runtime: "docker" },
        { problemId: "cloud-only", runtime: "docker", supportsDivisions: true },
      ],
    });
    const { container } = render(<EventCreatePage config={config} />);
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[1]?.setInputValue("2");
    wrapper.findAllInputs()[0]?.setInputValue("Divided Cup");
    const picker = multiselect(container);
    await waitFor(() => expect(picker?.findOptions().length).toBeGreaterThan(1));
    picker?.toggleProblem("cloud-only");
    const submit = screen.getByRole("button", { name: "event_create.submit" });
    await waitFor(() => expect(submit).toBeEnabled());

    fireEvent.click(screen.getByRole("button", { name: "divisions.create_header" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "divisions.create_enable" }));
    expect(submit).toBeDisabled();
    fireEvent.change(screen.getByRole("textbox", { name: "divisions.agent_model" }), {
      target: { value: " shared model " },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "divisions.agent_budget" }), {
      target: { value: "10 USD" },
    });
    // No division is picked on the organizer's behalf.
    expect(screen.getByText("divisions.unassigned_teams")).toBeInTheDocument();
    expect(submit).toBeDisabled();
    for (const [row, division] of ["human", "ai"].entries()) {
      const select = wrapper.findSelect(`[data-testid="team-division-${row}"]`);
      select?.openDropdown();
      select?.selectOptionByValue(division, { expandToViewport: true });
    }
    expect(submit).toBeEnabled();
    picker?.toggleProblem("sqli-demo");
    expect(screen.getByText("divisions.unsupported_problems")).toBeInTheDocument();
    expect(submit).toBeDisabled();
    picker?.toggleProblem("sqli-demo");

    fireEvent.click(submit);
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalled());
    const request = mocks.createEvent.mock.calls[0]?.[1];
    expect(request.divisions).toEqual({ agentModel: "shared model", agentBudget: "10 USD" });
    expect(request.teams).toEqual([
      { internalSlug: "team-1", division: "human" },
      { internalSlug: "team-2", division: "ai" },
    ]);
  });

  it("drops the divisions again when the organizer switches them off (#3591)", async () => {
    get.mockResolvedValue({
      items: [{ problemId: "cloud-only", runtime: "docker", supportsDivisions: true }],
    });
    const { container } = render(<EventCreatePage config={config} />);
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[1]?.setInputValue("1");
    wrapper.findAllInputs()[0]?.setInputValue("One ranking");
    multiselect(container)?.toggleProblem("cloud-only");
    fireEvent.click(screen.getByRole("button", { name: "divisions.create_header" }));
    const enable = screen.getByRole("checkbox", { name: "divisions.create_enable" });
    fireEvent.click(enable);
    const select = wrapper.findSelect('[data-testid="team-division-0"]');
    select?.openDropdown();
    select?.selectOptionByValue("ai", { expandToViewport: true });
    fireEvent.click(enable);
    fireEvent.click(screen.getByRole("button", { name: "event_create.submit" }));
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalled());
    const request = mocks.createEvent.mock.calls[0]?.[1];
    expect(request).not.toHaveProperty("divisions");
    expect(request.teams).toEqual([{ internalSlug: "team-1" }]);
  });

  it("does not offer divisions in a cloud console, which cannot run them (#3591)", () => {
    render(<EventCreatePage config={{ ...config, mode: "cloud-host" }} />);
    expect(screen.queryByText("divisions.create_header")).not.toBeInTheDocument();
  });

  it("keeps the explicit legacy adapter fixture separate from production local startup", async () => {
    get.mockImplementation(async (path: string) => {
      if (path === "host/catalog")
        return { items: [{ problemId: "cloud-only", runtime: "cloudformation" }] };
      if (path === "admin/competitor-accounts")
        return {
          items: [
            {
              awsAccountId: "111111111111",
              region: "ap-northeast-1",
              competitorRoleName: "TenkaCloud-CompetitorDeploy-Role",
              verified: true,
              createdAt: "2026-09-30T00:00:00.000Z",
              updatedAt: "2026-09-30T00:00:00.000Z",
            },
          ],
        };
      throw new Error(`Unexpected host API path: ${path}`);
    });
    const { container } = render(
      <EventCreatePage config={{ ...config, hostAwsRegion: "ap-northeast-1" }} />,
    );
    await waitFor(() => expect(get).toHaveBeenCalledWith("admin/competitor-accounts"));
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[1]?.setInputValue("1");
    wrapper.findAllInputs()[0]?.setInputValue("Cloud Cup");
    const picker = multiselect(container);

    picker?.toggleProblem("cloud-only");
    await waitFor(() =>
      expect(screen.getByText("event_create.col_aws_account")).toBeInTheDocument(),
    );
    expect(screen.getByText("event_create.col_team_region")).toBeInTheDocument();
    const accountSelect = wrapper.findSelect('[data-testid="team-account-0"]');
    accountSelect?.openDropdown();
    await waitFor(() =>
      expect(
        accountSelect
          ?.findDropdown({ expandToViewport: true })
          .findOptions()
          .some((option) => option.getElement().textContent?.includes("111111111111")),
      ).toBe(true),
    );
    accountSelect?.selectOptionByValue("111111111111", { expandToViewport: true });
    fireEvent.click(screen.getByRole("button", { name: "event_create.submit" }));
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalledTimes(1));
    const request = mocks.createEvent.mock.calls[0]?.[1];
    expect(request.teams).toEqual([{ internalSlug: "team-1", awsAccountId: "111111111111" }]);
    expect(request.problems).toEqual([
      { problemId: "cloud-only", defaultRegion: "ap-northeast-1" },
    ]);
  });

  it.each([
    { maxTeams: 40, maxEventJobs: 512, teams: 5, problems: 20 },
    { maxTeams: 40, maxEventJobs: 99, teams: 5, problems: 19 },
    { maxTeams: 4, maxEventJobs: 512, teams: 4, problems: 20 },
  ])(
    "bounds a requested 5-team × 20-problem event before submission: %j",
    async (limits) => {
      const problems = Array.from({ length: 20 }, (_, i) =>
        problem(`exercise-${i}`, "docker", "compose"),
      );
      mocks.listProblemSummaries.mockReturnValue(problems);
      get.mockResolvedValue({
        limits: { maxTeams: limits.maxTeams, maxEventJobs: limits.maxEventJobs },
        items: problems.map((item) => ({ problemId: item.id, runtime: "docker" })),
      });
      const { container } = render(<EventCreatePage config={config} />);
      await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
      const wrapper = createWrapper(container);
      wrapper.findAllInputs()[0]?.setInputValue("100 entries");
      wrapper.findAllInputs()[1]?.setInputValue("5");
      const picker = multiselect(container);

      await waitFor(() => expect(picker?.findOptions()).toHaveLength(6));
      for (const item of problems) picker?.toggleProblem(item.id);
      const submit = screen.getByRole("button", { name: "event_create.submit" });
      expect(submit).toBeEnabled();
      expect(wrapper.findAllInputs()[1]?.findNativeInput().getElement()).toHaveValue(limits.teams);
      expect(screen.queryByText("local_host.job_count_invalid")).toBeNull();
      fireEvent.click(submit);
      await waitFor(() => expect(mocks.createEvent).toHaveBeenCalledTimes(1));
      const body = mocks.createEvent.mock.calls[0]?.[1];
      expect(body.teams).toHaveLength(limits.teams);
      expect(body.problems).toHaveLength(limits.problems);
      // Twenty real Cloudscape selection/rerender cycles exceed the default five seconds
      // under CI coverage instrumentation. Keep every capacity assertion and bound this
      // full-size interaction separately; this is not a production latency threshold.
    },
    20_000,
  );

  it("keeps invalid team ID guidance visible after collapsing and restores submission after correction", async () => {
    const { container } = render(<EventCreatePage config={config} />);
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    const wrapper = createWrapper(container);
    wrapper.findAllInputs()[0]?.setInputValue("Team settings recovery");
    multiselect(container)?.toggleProblem("sqli-demo");
    const section = wrapper.findExpandableSection('[data-testid="team-settings"]');
    expect(section?.findExpandedContent()).toBeNull();
    section?.findExpandButton().click();
    wrapper.findInput('[data-testid="team-slug-0"]')?.setInputValue("Invalid ID!");
    section?.findExpandButton().click();
    expect(section?.findExpandedContent()).toBeNull();
    expect(screen.getByText("event_create.team_id_invalid")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "event_create.submit" })).toBeDisabled();
    section?.findExpandButton().click();
    wrapper.findInput('[data-testid="team-slug-0"]')?.setInputValue("team-recovered");
    expect(screen.queryByText("event_create.team_id_invalid")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "event_create.submit" })).toBeEnabled();
  });

  it("retries catalog failure without losing entered event data", async () => {
    get.mockRejectedValueOnce(new Error("catalog temporarily unavailable"));
    const { container } = render(<EventCreatePage config={config} />);
    createWrapper(container).findAllInputs()[0]?.setInputValue("Keep this event");
    expect(await screen.findByText("catalog temporarily unavailable")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "event_create.submit" })).toBeDisabled();
    get.mockResolvedValue({ items: [{ problemId: "sqli-demo", runtime: "docker" }] });
    fireEvent.click(screen.getByRole("button", { name: "event_create.accounts_reload" }));
    await waitFor(() =>
      expect(screen.queryByText("catalog temporarily unavailable")).not.toBeInTheDocument(),
    );
    expect(createWrapper(container).findAllInputs()[0]?.findNativeInput().getElement()).toHaveValue(
      "Keep this event",
    );
    multiselect(container)?.toggleProblem("sqli-demo");
    expect(screen.getByRole("button", { name: "event_create.submit" })).toBeEnabled();
  });

  it("reopens capacity after deselection and limits team increases without dropping selected problems", async () => {
    const problems = [
      problem("first", "docker", "compose"),
      problem("second", "docker", "compose"),
      problem("third", "docker", "compose"),
    ];
    mocks.listProblemSummaries.mockReturnValue(problems);
    get.mockResolvedValue({
      limits: { maxTeams: 40, maxEventJobs: 6 },
      items: problems.map((item) => ({ problemId: item.id, runtime: "docker" })),
    });
    const { container } = render(<EventCreatePage config={config} />);
    await waitFor(() => expect(get).toHaveBeenCalledWith("host/catalog"));
    const wrapper = createWrapper(container);
    const picker = multiselect(container);
    wrapper.findAllInputs()[1]?.setInputValue("3");

    picker?.toggleProblem("first");
    picker?.toggleProblem("second");
    const third = () =>
      picker?.findOptions().find((option) => option.getElement().textContent?.includes("third"));
    expect(third()?.isDisabled()).toBe(true);
    wrapper.findAllInputs()[1]?.setInputValue("40");
    expect(wrapper.findAllInputs()[1]?.findNativeInput().getElement()).toHaveValue(3);
    picker?.toggleProblem("second");
    expect(third()?.isDisabled()).toBe(false);
    picker?.toggleProblem("third");
    wrapper.findAllInputs()[0]?.setInputValue("Bounded selection");
    fireEvent.click(screen.getByRole("button", { name: "event_create.submit" }));
    await waitFor(() => expect(mocks.createEvent).toHaveBeenCalledTimes(1));
    expect(
      mocks.createEvent.mock.calls[0]?.[1].problems.map(
        (item: { problemId: string }) => item.problemId,
      ),
    ).toEqual(["first", "third"]);
  });

  it("says so when the host catalog cannot be loaded", async () => {
    get.mockRejectedValue(new Error("host unreachable"));
    render(<EventCreatePage config={config} />);
    expect(await screen.findByText("local_host.catalog_error_header")).toBeInTheDocument();
    expect(screen.getByText(/host unreachable/u)).toBeInTheDocument();
  });
});
