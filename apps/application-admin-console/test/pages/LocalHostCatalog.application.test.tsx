import createWrapper from "@cloudscape-design/components/test-utils/dom";
import { render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, expect, it, vi } from "vitest";
import type { AppConfig } from "../../src/config";
import type { HostProblemMetadata } from "../../src/data/problem-types";
import {
  findProblem,
  includeHostProblems,
  listProblemSummaries,
  PROBLEM_CATALOG,
} from "../../src/data/problems";
import { I18nProvider } from "../../src/i18n";
import { EventCreatePage } from "../../src/pages/EventCreate";
import { LocalHostCatalogPage } from "../../src/pages/LocalHostCatalog";

const { api } = vi.hoisted(() => ({ api: { get: vi.fn(), post: vi.fn() } }));
vi.mock("../../src/api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/api/client")>()),
  useApiClient: () => api,
}));

const config: AppConfig = {
  mode: "local-host",
  cognitoDomain: "http://localhost/api/host",
  cognitoClientId: "local-host",
  redirectUri: "http://localhost/callback",
  scope: "",
  tenantId: "local-host",
  tenantName: "Local competition",
  apiBaseUrl: "http://localhost/api",
  samlIdpDirectory: {},
};
/** What the host sends about an application that the organizer named with --application. */
const orderDesk: HostProblemMetadata = {
  id: "order-desk",
  name: "Order Desk",
  category: "Challenge",
  status: "draft",
  difficulty: 1,
  estimatedDuration: "30 分",
  shortDescription: "Order Desk が動く環境を調べる問題です。",
  description: "",
  learningGoals: [],
  exposedPorts: [],
  tags: ["application"],
  runtime: { provider: "aws", engine: "application" },
};

afterEach(() => includeHostProblems([]));

it.each([
  ["the problem list", <LocalHostCatalogPage key="list" config={config} />],
  ["the event form", <EventCreatePage key="form" config={config} />],
])("shows a problem that only the running host knows in %s", async (_name, page) => {
  api.get.mockResolvedValue({
    items: [{ problemId: "order-desk", runtime: "application", metadata: orderDesk }],
  });
  const { container } = render(
    <I18nProvider>
      <MemoryRouter>{page}</MemoryRouter>
    </I18nProvider>,
  );
  await waitFor(() =>
    expect(screen.getAllByText(orderDesk.shortDescription).length).toBeGreaterThan(0),
  );
  expect(createWrapper(container).getElement()).toHaveTextContent("Order Desk");
});

it("shows the host's own edition of a problem and forgets what an earlier host said", () => {
  const [bundled] = PROBLEM_CATALOG;
  if (!bundled) throw new Error("The catalog is empty.");
  includeHostProblems([orderDesk, { ...orderDesk, id: bundled.id, name: "Other name" }]);
  expect(findProblem("order-desk")?.name).toBe("Order Desk");
  expect(findProblem(bundled.id)?.name).toBe("Other name");
  expect(listProblemSummaries()).toHaveLength(PROBLEM_CATALOG.length + 1);

  includeHostProblems([]);
  expect(findProblem("order-desk")).toBeUndefined();
  expect(findProblem(bundled.id)).toBe(bundled);
});
