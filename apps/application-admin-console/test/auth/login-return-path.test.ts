import { describe, expect, it } from "vitest";
import { buildLoginReturnPath, readLoginReturnPathState } from "../../src/auth/login-return-path";

describe("login return path", () => {
  it("should preserve a same-app deep link with its query and hash", () => {
    const path = buildLoginReturnPath({
      pathname: "/events/event-1",
      search: "?view=logs",
      hash: "#latest",
    });
    expect(path).toBe("/events/event-1?view=logs#latest");
    expect(readLoginReturnPathState({ returnPath: path })).toBe(path);
  });

  it("should fall back to home when the current location is not a safe deep link", () => {
    // sanitize が undefined を返す location は `?? DEFAULT_RETURN_PATH` で home に倒す (line 13 の枝)。
    expect(buildLoginReturnPath({ pathname: "/login", search: "", hash: "" })).toBe("/");
  });

  it("should reject external, protocol-relative, and auth-loop paths", () => {
    for (const path of ["https://attacker.example/", "//attacker.example/", "/login?again=1", 1])
      expect(readLoginReturnPathState({ returnPath: path })).toBeUndefined();
  });
});
