import { describe, expect, it } from "vitest";
import { inTimeZone } from "../../src/lib/scheduled-times";

describe("inTimeZone", () => {
  const at = "2026-12-24T09:00:00.000Z";

  it("reads a stored time as the people of its zone do", () => {
    expect(inTimeZone(at, "Asia/Tokyo")).toMatch(/6:00.*\(Asia\/Tokyo\)$/u);
  });

  it("shows nothing for a zone that is missing or that this browser does not know", () => {
    expect(inTimeZone(at, undefined)).toBeUndefined();
    expect(inTimeZone(at, "Atlantis/Capital")).toBeUndefined();
  });

  it("takes a time that is none for a time in no zone", () => {
    expect(inTimeZone("soon", "Asia/Tokyo")).toBeUndefined();
  });
});
