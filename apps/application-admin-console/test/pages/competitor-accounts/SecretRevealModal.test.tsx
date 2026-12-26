import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CreateCompetitorAccountResponse } from "../../../src/api/competitor-accounts-client";
import {
  COMPETITOR_ACCOUNT_ONBOARDING_URL,
  COMPETITOR_BOOTSTRAP_TEMPLATE_URL,
} from "../../../src/lib/competitor-bootstrap";
import { SecretRevealModal } from "../../../src/pages/competitor-accounts/SecretRevealModal";

/**
 * SecretRevealModal: secret null → 非表示、 secret あり → 手順と CopyableField を描画し、 まとめて
 * copy できる。 useT は安定 echo、 competitor-bootstrap lib は実物。
 */
vi.mock("../../../src/i18n", () => {
  const t = (key: string) => key;
  return { useT: () => t };
});

const secret: CreateCompetitorAccountResponse = {
  tenkaCloudAccountId: "999988887777",
  externalId: "ext-abc",
  competitorRoleName: "TenkaCompetitorRole",
} as CreateCompetitorAccountResponse;

const writeText = vi.fn().mockResolvedValue(undefined);

beforeEach(() => {
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  writeText.mockClear();
});

afterEach(() => vi.useRealTimers());

describe("SecretRevealModal", () => {
  it("should render nothing when secret is null", () => {
    const { container } = render(<SecretRevealModal secret={null} onDismiss={vi.fn()} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("should reveal the secret fields and dismiss", () => {
    const onDismiss = vi.fn();
    render(<SecretRevealModal secret={secret} onDismiss={onDismiss} />);
    expect(screen.getByText("competitor_accounts.secret_modal_header")).toBeInTheDocument();
    expect(screen.getByText("999988887777")).toBeInTheDocument(); // CopyableField value
    expect(screen.getByText("ext-abc")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "competitor_accounts.secret_modal_close" }));
    expect(onDismiss).toHaveBeenCalled();
  });

  it("shows manual host bootstrap steps and copies the exact details without a launch link", async () => {
    render(<SecretRevealModal secret={secret} onDismiss={vi.fn()} />);
    expect(screen.getByText("competitor_accounts.host_secret_warning_header")).toBeInTheDocument();
    expect(screen.getByText("competitor_accounts.host_secret_warning_body")).toBeInTheDocument();
    expect(screen.getByText("competitor_accounts.host_secret_step_1")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "competitor-bootstrap.yaml (raw)" })).toHaveAttribute(
      "href",
      COMPETITOR_BOOTSTRAP_TEMPLATE_URL,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "competitor_accounts.host_secret_copy_all" }),
    );
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith(
        [
          "TenkaCloud competitor bootstrap",
          "TenkaCloudAccountId: 999988887777",
          "ExternalId: ext-abc",
          "RoleName: TenkaCompetitorRole",
          `Download competitor-bootstrap.yaml: ${COMPETITOR_BOOTSTRAP_TEMPLATE_URL}`,
          `Organizations StackSets or individual-account setup: ${COMPETITOR_ACCOUNT_ONBOARDING_URL}`,
          "Use the same template and all 3 parameters. Deploy the bootstrap in only one region per account; IAM roles are global.",
          "Without Organizations, create the stack manually in each competitor AWS account. After either setup path, ask the organizer to verify the roles.",
        ].join("\n"),
      ),
    );
  });
});

describe("Simulator bootstrap safety", () => {
  const simulator = {
    endpoint: "http://127.0.0.1:4566",
    awsAccountId: "000000000000",
    bootstrapRoleName: "TenkaCloud-SimulatorDeploy-Role",
  };
  it("never exposes real AWS links or ExternalId in simulator mode", () => {
    render(<SecretRevealModal secret={{ ...secret, simulator }} onDismiss={vi.fn()} />);
    expect(screen.getByText(/AWS_ENDPOINT_URL: http:\/\/127.0.0.1:4566/u)).toBeInTheDocument();
    expect(screen.queryByText(secret.externalId ?? "")).not.toBeInTheDocument();
    expect(screen.queryAllByRole("link")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: /copy/u })).not.toBeInTheDocument();
    expect(writeText).not.toHaveBeenCalled();
  });
  it("accepts secret-free simulator responses", () => {
    render(
      <SecretRevealModal
        secret={{ ...secret, externalId: undefined, simulator }}
        onDismiss={vi.fn()}
      />,
    );
    expect(screen.getByText("competitor_accounts.simulator_verify")).toBeInTheDocument();
    expect(screen.queryAllByRole("link")).toHaveLength(0);
  });
  it("fails closed for malformed simulator endpoints and missing ordinary bootstrap secret", () => {
    const view = render(
      <SecretRevealModal
        secret={{
          ...secret,
          simulator: { ...simulator, endpoint: "https://console.aws.amazon.com" },
        }}
        onDismiss={vi.fn()}
      />,
    );
    expect(screen.getByText("competitor_accounts.simulator_invalid")).toBeInTheDocument();
    expect(screen.queryAllByRole("link")).toHaveLength(0);
    view.rerender(
      <SecretRevealModal secret={{ ...secret, externalId: undefined }} onDismiss={vi.fn()} />,
    );
    expect(screen.getByText("competitor_accounts.secret_missing")).toBeInTheDocument();
    expect(screen.queryAllByRole("link")).toHaveLength(0);
  });
});
