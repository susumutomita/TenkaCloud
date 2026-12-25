import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { FriendlyErrorAlert } from "../../src/components/FriendlyErrorAlert";

/**
 * FriendlyErrorAlert (#665): title + optional hint の表示を pin。
 */
describe("FriendlyErrorAlert", () => {
  it("should render the title only when there is no hint", () => {
    render(<FriendlyErrorAlert error={{ title: "Deploy failed" }} />);
    expect(screen.getByText("Deploy failed")).toBeInTheDocument();
  });

  it("should render the hint when present", () => {
    render(<FriendlyErrorAlert error={{ title: "Failed", hint: "Check the ExternalId." }} />);
    expect(screen.getByText("Check the ExternalId.")).toBeInTheDocument();
  });
});
