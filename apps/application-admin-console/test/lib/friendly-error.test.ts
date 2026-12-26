import { describe, expect, it } from "vitest";
import { ApiError } from "../../src/api/client";
import { toFriendlyError } from "../../src/lib/friendly-error";

describe("toFriendlyError", () => {
  it("should show what the server says instead of the code of an unclassified refusal", () => {
    const message = "Could not verify the competitor role. Check the account, role and ExternalId.";
    const err = new ApiError(
      422,
      JSON.stringify({ error: "request_failed", kind: "request_failed", message }),
    );
    expect(toFriendlyError(err).title).toBe(`エラー (422) — ${message}`);
  });

  it("should include status code in title but NOT emit raw JSON for unknown error codes", () => {
    const err = new ApiError(500, '{"error":"unknown_thing","message":"boom"}');
    const fe = toFriendlyError(err);
    expect(fe.title).toContain("500");
    expect(fe.title).not.toContain("{");
    expect(fe.title).not.toContain('"error"');
  });

  it("should parse body in `API 409: ...` form (= regression case where upstream already prefixed)", () => {
    const err = new ApiError(409, 'API 409: {"error":"team_credential_limit_reached"}');
    const fe = toFriendlyError(err);
    expect(fe.title).toBe("チームの認証情報はこれ以上登録できません");
  });

  it("should put raw text into hint when backend returns only text (= neither JSON nor an error key)", () => {
    const err = new ApiError(500, "Internal Server Error");
    const fe = toFriendlyError(err);
    expect(fe.title).toContain("500");
    expect(fe.hint).toBe("Internal Server Error");
  });

  it("should use message only as title for Error other than ApiError", () => {
    const fe = toFriendlyError(new Error("Network down"));
    expect(fe.title).toBe("Network down");
  });

  it("should toString non-Error values such as strings and use as title", () => {
    const fe = toFriendlyError("plain string");
    expect(fe.title).toBe("plain string");
  });

  it("should fall back to a status-only title when the body looks like JSON but is malformed", () => {
    // `{` 始まりだが JSON として壊れている → extractBackendEnvelope の JSON.parse が throw →
    // envelope=null → status だけの generic title + raw body を hint に残す。
    const err = new ApiError(500, "{not: valid json");
    const fe = toFriendlyError(err);
    expect(fe.title).toBe("エラー (500)");
    expect(fe.hint).toBe("{not: valid json");
  });

  it("should map a non-ApiError Error to its message and stringify unknown throwables", () => {
    expect(toFriendlyError(new Error("network down")).title).toBe("network down");
    expect(toFriendlyError("weird").title).toBe("weird");
  });

  it("should keep the raw error code + status when the code is unknown to the mapping", () => {
    const fe = toFriendlyError(new ApiError(422, '{"error":"brand_new_code","message":"details"}'));
    expect(fe.title).toBe("エラー (422) — brand_new_code");
    expect(fe.hint).toBe("details");
  });

  it("should use the message when the error code is not a string", () => {
    // error が非 string → code=null → message を title に併記、 hint は出さない。
    const fe = toFriendlyError(new ApiError(422, '{"error":123,"message":"boom"}'));
    expect(fe.title).toBe("エラー (422) — boom");
    expect(fe.hint).toBeUndefined();
  });

  it("should show a status-only title when neither code nor message is present", () => {
    const fe = toFriendlyError(new ApiError(500, '{"unrelated":"field"}'));
    expect(fe.title).toBe("エラー (500)");
    expect(fe.hint).toBeUndefined();
  });

  it("should fall back to the stripped raw message when the body is not JSON", () => {
    // ApiError は `API <status>: <body>` を組むので、 body のみを渡す。
    const fe = toFriendlyError(new ApiError(500, "plain failure text"));
    expect(fe.title).toBe("エラー (500)");
    expect(fe.hint).toBe("plain failure text");
  });

  it("should leave hint undefined when the non-JSON message is empty after stripping the prefix", () => {
    const fe = toFriendlyError(new ApiError(500, ""));
    expect(fe.title).toBe("エラー (500)");
    expect(fe.hint).toBeUndefined();
  });

  it("should explain the team credential limit and how to free a slot (#3290)", () => {
    const err = new ApiError(409, '{"error":"team_credential_limit_reached","limit":99}');
    const fe = toFriendlyError(err);
    expect(fe.title).toBe("チームの認証情報はこれ以上登録できません");
    expect(fe.hint).toMatch(/失効してから登録/);
  });
});
