import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type * as React from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ParticipantEndpointView } from "../api/portal-client";
import { I18nProvider } from "../i18n";

vi.mock("../api/portal-client", async () => {
  const actual =
    await vi.importActual<typeof import("../api/portal-client")>("../api/portal-client");
  return {
    ...actual,
    putProblemEndpointOverride: vi.fn(),
    deleteProblemEndpointOverride: vi.fn(),
  };
});

const { putProblemEndpointOverride, deleteProblemEndpointOverride, PortalValidationError } =
  await import("../api/portal-client");
const { EndpointOverrideForm } = await import("./EndpointOverrideForm");

const mockPut = putProblemEndpointOverride as ReturnType<typeof vi.fn>;
const mockDelete = deleteProblemEndpointOverride as ReturnType<typeof vi.fn>;
const onEndpointsChange = vi.fn();

beforeEach(() => window.localStorage.setItem("tenkacloud.portal.locale", "ja"));
afterEach(() => {
  mockPut.mockReset();
  mockDelete.mockReset();
  onEndpointsChange.mockReset();
});

function withI18n(node: React.ReactNode) {
  return <I18nProvider>{node}</I18nProvider>;
}

const endpoint = (overrides: Partial<ParticipantEndpointView> = {}): ParticipantEndpointView => ({
  slot: "users",
  overridable: true,
  defaultKey: "BaseUrl",
  ...overrides,
});

const baseProps = {
  apiBaseUrl: "https://api.x",
  sessionToken: "k",
  problemId: "p1",
  listError: undefined,
  onEndpointsChange,
};

describe("EndpointOverrideForm (Issue #607 / #2661)", () => {
  it("should render the endpoint registry supplied by ProblemDetail", () => {
    render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[
            endpoint({
              label: "Users service",
              defaultUrl: "https://ec2/users",
              effectiveUrl: "https://ec2/users",
            }),
          ]}
        />,
      ),
    );
    expect(screen.getByText("Users service")).toBeInTheDocument();
    expect(screen.getByText("https://ec2/users")).toBeInTheDocument();
  });

  it("should show loading, list-error, and empty states without fetching independently", () => {
    const loading = render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={undefined} />));
    expect(screen.getByText(/endpoint/i)).toBeInTheDocument();
    loading.unmount();

    const failed = render(
      withI18n(<EndpointOverrideForm {...baseProps} endpoints={undefined} listError="list boom" />),
    );
    expect(screen.getByText("list boom")).toBeInTheDocument();
    failed.unmount();

    const empty = render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[]} />));
    expect(empty.container.textContent).not.toContain("Endpoint 登録");
  });

  it("should show a fixed-slot note and a diagnostic default key while no URL exists", () => {
    render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[
            endpoint({
              slot: "fixed",
              label: "Fixed service",
              overridable: false,
              defaultKey: "RegisteredUrl",
            }),
          ]}
        />,
      ),
    );
    expect(screen.getByText(/この slot は override 不可/)).toBeInTheDocument();
    expect(screen.getByText("RegisteredUrl")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "登録" })).not.toBeInTheDocument();
  });

  it("should say the URL is not auto-filled when deploy completed with an empty output (ja / en)", () => {
    const view = render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[endpoint({ defaultKey: "FrontendUrl", defaultOutputEmpty: true })]}
        />,
      ),
    );
    expect(view.container.textContent).toContain("自動では入りません");
    expect(view.container.textContent).toContain("FrontendUrl");
    expect(view.container.textContent).not.toContain("から自動取得します");
    view.unmount();

    window.localStorage.setItem("tenkacloud.portal.locale", "en");
    const en = render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[endpoint({ defaultKey: "FrontendUrl", defaultOutputEmpty: true })]}
        />,
      ),
    );
    expect(en.container.textContent).toContain("will not be filled in automatically");
    expect(en.container.textContent).not.toContain("will be auto-fetched");
  });

  it("should offer the scoring address as text to register, never as a link to open", async () => {
    // eslint-disable-next-line sonarjs/no-clear-text-protocols -- The Simulator's scoring address is HTTP; no connection is made.
    const target = "http://ec2-10-0-1-5.ap-northeast-1.compute.simulator.invalid:8080";
    const slot = endpoint({ slot: "api", label: "API", scoringTarget: target });
    const registered = { ...slot, overrideUrl: target, effectiveUrl: target };
    mockPut.mockResolvedValue({ teamId: "t", endpoints: [registered] });
    const user = userEvent.setup();
    const view = render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[slot]} />));
    expect(screen.getByText(target)).toBeInTheDocument();
    expect(screen.getByText(/ブラウザーでは開けません/)).toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "API の採点用の接続先を入力欄に入れる" }));
    expect(screen.getByRole("textbox")).toHaveValue(target);
    expect(mockPut).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "登録" }));
    expect(mockPut).toHaveBeenCalledWith("https://api.x", "k", "p1", "api", target);

    // Once it is registered there is nothing left to suggest.
    view.rerender(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[registered]} />));
    expect(screen.queryByText(/採点用の接続先/)).not.toBeInTheDocument();
  });

  it("should keep the wait-for-deploy text before deploy completes", () => {
    const view = render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[endpoint({ defaultKey: "FrontendUrl" })]}
        />,
      ),
    );
    expect(view.container.textContent).toContain("から自動取得します");
    expect(view.container.textContent).not.toContain("自動では入りません");
  });

  it("should publish the server response after saving an override", async () => {
    const user = userEvent.setup();
    const next = [
      endpoint({
        defaultUrl: "https://ec2/users",
        overrideUrl: "https://lambda.example/",
        effectiveUrl: "https://lambda.example/",
      }),
    ];
    mockPut.mockResolvedValue({ teamId: "t1", endpoints: next });
    render(
      withI18n(
        <EndpointOverrideForm
          {...baseProps}
          endpoints={[
            endpoint({
              defaultUrl: "https://ec2/users",
              effectiveUrl: "https://ec2/users",
            }),
          ]}
        />,
      ),
    );

    await user.type(
      screen.getByPlaceholderText("https://example.com/api"),
      next[0]?.effectiveUrl ?? "",
    );
    await user.click(screen.getByRole("button", { name: "登録" }));

    await waitFor(() => expect(onEndpointsChange).toHaveBeenCalledWith(next));
  });

  it("should show a localized validation error", async () => {
    const user = userEvent.setup();
    mockPut.mockRejectedValue(new PortalValidationError("invalid_url"));
    render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[endpoint()]} />));
    await user.type(screen.getByPlaceholderText("https://example.com/api"), "not-a-url");
    await user.click(screen.getByRole("button", { name: "登録" }));
    expect(await screen.findByText(/URL の形式が不正です/)).toBeInTheDocument();
  });

  it("should publish the server response after clearing an override", async () => {
    const user = userEvent.setup();
    const current = endpoint({
      defaultUrl: "https://ec2/users",
      overrideUrl: "https://lambda/",
      effectiveUrl: "https://lambda/",
    });
    const next = [endpoint({ defaultUrl: current.defaultUrl, effectiveUrl: current.defaultUrl })];
    mockDelete.mockResolvedValue({ teamId: "t1", endpoints: next });
    render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[current]} />));

    await user.click(screen.getByRole("button", { name: "override 解除" }));

    await waitFor(() => expect(onEndpointsChange).toHaveBeenCalledWith(next));
  });

  it("should reject an empty override before calling the API", async () => {
    const user = userEvent.setup();
    render(withI18n(<EndpointOverrideForm {...baseProps} endpoints={[endpoint()]} />));
    await user.click(screen.getByRole("button", { name: "登録" }));
    expect(screen.getByText("URL を入力してください")).toBeInTheDocument();
    expect(mockPut).not.toHaveBeenCalled();
  });
});
