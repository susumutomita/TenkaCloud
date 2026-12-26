import { afterEach, describe, expect, it } from "vitest";
import {
  resolveScheduledStartInput,
  validateEndsAtInput,
} from "../hooks/event-operations-validation";
import {
  deviceTimeZone,
  instantsOf,
  inTimeZone,
  reservedEnd,
  unreadyTeams,
} from "./scheduled-times";

const zone = process.env.TZ;
afterEach(() => {
  if (zone === undefined) delete process.env.TZ;
  else process.env.TZ = zone;
});

describe("times picked on this device", () => {
  it("are read in its time zone", () => {
    process.env.TZ = "Asia/Tokyo";
    expect(deviceTimeZone()).toBe("Asia/Tokyo");
    expect(instantsOf("2027-03-14", "02:30").map((at) => at.toISOString())).toEqual([
      "2027-03-13T17:30:00.000Z",
    ]);
    expect(instantsOf("", "02:30")).toEqual([]);
  });

  it("are refused where daylight saving time skips or repeats them", () => {
    process.env.TZ = "America/New_York";
    const now = Date.parse("2027-01-01T00:00:00Z");
    expect(instantsOf("2027-03-14", "02:30")).toEqual([]);
    expect(instantsOf("2027-11-07", "01:30")).toHaveLength(2);
    expect(instantsOf("2027-11-07", "02:30")).toHaveLength(1);
    expect(validateEndsAtInput("2027-03-14", "02:30", undefined, now)).toEqual({
      canSubmit: false,
      errorKey: "event_detail.error_time_skipped",
    });
    expect(validateEndsAtInput("2027-11-07", "01:30", undefined, now).errorKey).toBe(
      "event_detail.error_time_twice",
    );
    expect(resolveScheduledStartInput("2027-11-07", "01:30", now, (key) => key)).toEqual({
      ok: false,
      error: "event_detail.error_time_twice",
    });
    expect(resolveScheduledStartInput("2027-03-14", "03:30", now, (key) => key)).toEqual({
      ok: true,
      startsAt: "2027-03-14T07:30:00.000Z",
    });
  });

  it("are shown in the zone they were chosen in, if this browser knows it", () => {
    expect(inTimeZone("2027-01-01T00:00:00Z", "Asia/Tokyo")).toMatch(/9:00.*\(Asia\/Tokyo\)/u);
    expect(inTimeZone("2027-01-01T00:00:00Z", undefined)).toBeUndefined();
    expect(inTimeZone("2027-01-01T00:00:00Z", "Mars/Olympus")).toBeUndefined();
  });
});

describe("a start on hold", () => {
  it("names the teams that are not ready", () => {
    const environment = (teamId: string, status: "COMPLETE" | "FAILED") => ({
      jobId: `${teamId}-${status}`,
      teamId,
      status,
    });
    const team = (teamId: string, displayName?: string) => ({
      teamId,
      internalSlug: `team-${teamId}`,
      displayName,
    });
    const detail = {
      teams: [team("a"), team("b", "Blue"), team("c")],
      problems: [
        { problemId: "p", defaultRegion: "local" },
        { problemId: "q", defaultRegion: "local" },
      ],
      deploymentsByProblem: {
        p: [environment("a", "COMPLETE"), environment("b", "FAILED"), environment("c", "COMPLETE")],
        q: [environment("a", "COMPLETE"), environment("b", "COMPLETE")],
      },
    };
    expect(unreadyTeams(detail)).toEqual(["Blue", "team-c"]);
  });

  it("keeps the length of the match", () => {
    const now = Date.parse("2027-01-01T12:00:00Z");
    const startsAt = "2027-01-01T09:00:00Z";
    const heldStart = { startsAt, endsAt: "2027-01-01T10:30:00Z" };
    expect(reservedEnd({ heldStart }, now)).toBe("2027-01-01T13:30:00.000Z");
    expect(reservedEnd({ heldStart: { startsAt } }, now)).toBeUndefined();
    expect(reservedEnd({ heldStart, endsAt: startsAt }, now)).toBe(startsAt);
    expect(reservedEnd({}, now)).toBeUndefined();
  });
});
