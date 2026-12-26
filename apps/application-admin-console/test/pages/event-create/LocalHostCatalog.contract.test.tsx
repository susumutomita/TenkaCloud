import { renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { ApiClient } from "../../../src/api/client";
import {
  hostProviderMode,
  useHostCatalog,
} from "../../../src/pages/event-create/LocalHostEventCreate";

it("uses the authenticated catalog's coordination runtime and preserves optional organizer content", async () => {
  const content = { description: "説明", learningGoals: ["証拠を調べる"] };
  const api = {
    get: vi.fn().mockResolvedValue({
      items: [
        { problemId: "duel", runtime: "coordination", content },
        { problemId: "compose", runtime: "compose" },
        { problemId: "aws", runtime: "cloudformation" },
      ],
      limits: { maxTeams: 2, maxEventJobs: 4 },
    }),
  };
  const { result } = renderHook(() => useHostCatalog(api as unknown as ApiClient));
  await waitFor(() => expect(result.current.loading).toBe(false));
  expect([...(result.current.coordination ?? [])]).toEqual(["duel"]);
  expect([...result.current.cloud]).toEqual(["aws"]);
  expect(result.current.supported).toEqual(new Set(["duel", "compose", "aws"]));
  expect(result.current.content?.get("duel")).toEqual(content);
  expect(result.current.content?.has("compose")).toBe(false);
  expect(result.current.limits.maxTeams).toBe(2);
});

it("preserves a host Docker warning while keeping absent Docker IDs unselectable", async () => {
  const warning = "Docker exercises are unavailable. Native problems remain available.";
  const api = {
    get: vi.fn().mockResolvedValue({
      items: [{ problemId: "crypto-battle", runtime: "coordination" }],
      warnings: [warning],
    }),
  };
  const { result } = renderHook(() => useHostCatalog(api as unknown as ApiClient));
  await waitFor(() => expect(result.current.loading).toBe(false));
  expect(result.current.warnings).toEqual([warning]);
  expect(result.current.supported.has("sqli-demo")).toBe(false);
  expect(result.current.supported.has("crypto-battle")).toBe(true);
});

it("asks every team for the destinations of the clouds that the chosen problems run in", async () => {
  const api = {
    get: vi.fn().mockResolvedValue({
      items: [
        { problemId: "duel", runtime: "coordination" },
        { problemId: "stack", runtime: "cloudformation" },
        { problemId: "elsewhere", runtime: "cloud", providers: ["azure"] },
        { problemId: "everywhere", runtime: "cloud", providers: ["aws", "gcp", "azure"] },
      ],
    }),
  };
  const { result } = renderHook(() => useHostCatalog(api as unknown as ApiClient));
  await waitFor(() => expect(result.current.loading).toBe(false));
  const mode = (...problems: string[]) => hostProviderMode(result.current, problems);
  expect(mode()).toEqual({ kind: "local" });
  expect(mode("duel")).toEqual({ kind: "local" });
  expect(mode("duel", "stack")).toEqual({ kind: "aws" });
  expect(mode("duel", "elsewhere")).toEqual({ kind: "composite", providers: ["azure"] });
  expect(mode("stack", "elsewhere")).toEqual({ kind: "composite", providers: ["aws", "azure"] });
  expect(mode("elsewhere", "everywhere")).toEqual({
    kind: "composite",
    providers: ["azure", "aws", "gcp"],
  });
});
