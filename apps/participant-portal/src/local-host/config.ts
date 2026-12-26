import type { AppConfig } from "../config";

export interface LocalHostRuntimeConfig {
  readonly mode?: string;
  readonly role?: string;
  readonly apiBaseUrl?: string;
  readonly hasAws?: boolean;
  readonly organizations?: boolean;
  readonly keys?: boolean;
  readonly practiceMinutes?: number;
}

export function localCompetitionConfig(runtime: LocalHostRuntimeConfig, origin: string): AppConfig {
  const expected = `${origin}/api`;
  if (
    runtime.mode !== "local-host" ||
    runtime.role !== "participant" ||
    runtime.apiBaseUrl !== expected
  )
    throw new Error(
      "Invalid competition configuration. No demo or automatic-login fallback is permitted.",
    );
  // Local hosting uses the competition portal and its normal team-key login.
  // Learning tracks belong to the self-paced/explicit learning entry points.
  return {
    apiBaseUrl: expected,
    coordinationApiUrl: expected,
    eventTitle: runtime.organizations ? "TenkaCloud" : "TenkaCloud Local Competition",
    eventRegion: "local",
    mode: "backend",
    cloudMode: "real",
    hasAws: runtime.hasAws === true,
    problemAuthorsSource: "runtime",
    publicWebSessions: true,
    ...(runtime.organizations === true ? { organizations: { keys: runtime.keys !== false } } : {}),
    ...(runtime.practiceMinutes ? { practiceMinutes: runtime.practiceMinutes } : {}),
  };
}
