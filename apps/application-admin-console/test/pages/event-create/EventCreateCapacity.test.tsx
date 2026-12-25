import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  EventCreateCapacityNotice,
  eventCapacity,
  eventCreationErrorMessage,
  type HostCatalog,
} from "../../../src/pages/event-create/LocalHostEventCreate";

vi.mock("../../../src/i18n", () => ({
  useT: () => (key: string, values?: unknown) => `${key}:${JSON.stringify(values)}`,
}));
const catalog: HostCatalog = {
  supported: new Set(),
  cloud: new Set(),
  error: null,
  loading: false,
  limits: { maxTeams: 40, maxEventJobs: 512 },
};
const supported = new Set(Array.from({ length: 60 }, (_, index) => `problem-${index}`));

describe("creation capacity", () => {
  it("bounds teams and problems by what the host can run together", () => {
    const host = { ...catalog, supported };
    expect(eventCapacity(true, host, 25, 20)).toMatchObject({
      maxTeams: 25,
      maxProblems: 20,
      teamCountInvalid: false,
      problemCountInvalid: false,
      jobCountInvalid: false,
    });
    expect(eventCapacity(true, host, 41, 1).teamCountInvalid).toBe(true);
    expect(eventCapacity(true, host, 40, 13)).toMatchObject({
      problemCountInvalid: true,
      jobCountInvalid: true,
    });
  });
  it("bounds the demo's form", () => {
    expect(eventCapacity(false, catalog, 49, 50)).toMatchObject({
      teamCountInvalid: false,
      problemCountInvalid: false,
    });
    expect(eventCapacity(false, catalog, 50, 50).teamCountInvalid).toBe(true);
    expect(eventCapacity(false, catalog, 49, 51).problemCountInvalid).toBe(true);
  });
  it("explains the actual maximum when too many problems are selected", () => {
    render(
      <EventCreateCapacityNotice
        local={false}
        catalog={catalog}
        capacity={eventCapacity(false, catalog, 1, 51)}
      />,
    );
    expect(screen.getByText('event_create.problem_count_invalid:{"max":50}')).toBeInTheDocument();
  });
});

it("explains the legacy coordination rejection and preserves unrelated failures", () => {
  const label = "別の対戦問題を選ぶには選択中の問題を解除してください";
  expect(
    eventCreationErrorMessage(
      new Error("API 422: Choose at most one coordination Battle per event."),
      label,
    ),
  ).toBe(label);
  expect(eventCreationErrorMessage(new Error("API 422: Unrelated failure"), label)).toBe(
    "API 422: Unrelated failure",
  );
});

it("shows the host's Docker capability warning before event creation", () => {
  const warning = "Docker exercises are unavailable. Native problems remain available.";
  render(
    <EventCreateCapacityNotice
      local
      catalog={{ ...catalog, warnings: [warning] }}
      capacity={eventCapacity(true, catalog, 1, 0)}
    />,
  );
  expect(screen.getByText(warning)).toBeInTheDocument();
});
