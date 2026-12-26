import { afterEach, describe, expect, it, vi } from "vitest";
import { loadConfig } from "./config";

afterEach(() => vi.unstubAllGlobals());

describe("loadConfig demo mode (#1954)", () => {
  it("should return a no-AWS demo config without asking a server", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    const cfg = await loadConfig({});
    expect(fetchMock).not.toHaveBeenCalled();
    expect(cfg.mode).toBe("demo");
    expect(cfg.tenantName).toBe("Demo competition");
    expect(cfg.apiBaseUrl).toBe("https://demo.invalid");
    expect(cfg.features).toEqual({
      nonAwsRuntime: false,
      redTeam: true,
      challengePrerequisiteGate: false,
    });
    // default participant-demo hand-off target
    expect(cfg.participantPortalUrl).toBe("/portal-demo");
  });

  it("should let VITE_DEMO_PARTICIPANT_URL override the participant hand-off target", async () => {
    const cfg = await loadConfig({ VITE_DEMO_PARTICIPANT_URL: "/demo/portal" });
    expect(cfg.participantPortalUrl).toBe("/demo/portal");
  });
});
