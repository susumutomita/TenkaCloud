import { describe, expect, it } from "vitest";
import {
  extractLoginKey,
  extractSessionToken,
} from "../../lib/problem-deploy/handlers/participant-handler/auth";

// generateTeamLoginKey() = crypto.randomBytes(32).toString("base64url") → 43 文字
const VALID = "AbCdEfGhIjKlMnOpQrStUvWxYzAbCdEfGhIjKlMnOpQ"; // 43 文字 base64url

describe("extractLoginKey", () => {
  it("should extract a 43-char base64url token from the Bearer prefix", () => {
    expect(VALID).toHaveLength(43);
    expect(extractLoginKey(`Bearer ${VALID}`)).toBe(VALID);
  });

  it("should be tolerant of prefix case", () => {
    expect(extractLoginKey(`bearer ${VALID}`)).toBe(VALID);
    expect(extractLoginKey(`BEARER ${VALID}`)).toBe(VALID);
  });

  it("undefined ヘッダは undefined", () => {
    expect(extractLoginKey(undefined)).toBeUndefined();
  });

  it("Bearer プレフィックスが無いと undefined", () => {
    expect(extractLoginKey(VALID)).toBeUndefined();
    expect(extractLoginKey(`Token ${VALID}`)).toBeUndefined();
  });

  it("空 / 空白のみ ヘッダは undefined", () => {
    expect(extractLoginKey("")).toBeUndefined();
    expect(extractLoginKey("   ")).toBeUndefined();
  });

  it("42 / 44 文字のキーは形式不一致で undefined", () => {
    expect(extractLoginKey(`Bearer ${VALID.slice(0, 42)}`)).toBeUndefined();
    expect(extractLoginKey(`Bearer ${VALID}A`)).toBeUndefined();
  });

  it("旧仕様 (24 文字) のキーは形式不一致で undefined", () => {
    // randomBytes(18) ベースに戻る regression を防ぐ。
    expect(extractLoginKey(`Bearer ${VALID.slice(0, 24)}`)).toBeUndefined();
  });

  it("base64url 外文字 (= や +, /, スペース) は undefined", () => {
    expect(extractLoginKey(`Bearer ${VALID.slice(0, 42)}=`)).toBeUndefined();
    expect(extractLoginKey(`Bearer ${VALID.slice(0, 42)}+`)).toBeUndefined();
    expect(extractLoginKey(`Bearer ${VALID.slice(0, 42)}/`)).toBeUndefined();
  });

  it("ハイフン / アンダースコアは base64url なので OK", () => {
    const withDashes = "AbCdEfGhIjKlMnOpQ_StU-WxYzAbCdEfGhIjKlMnOpQ"; // 43 文字
    expect(withDashes).toHaveLength(43);
    expect(extractLoginKey(`Bearer ${withDashes}`)).toBe(withDashes);
  });
});

describe("extractSessionToken", () => {
  it("takes a bounded session token and never a teamLoginKey", () => {
    const token = `tcps1.${"A".repeat(100)}`;
    expect(extractSessionToken(`Bearer ${token}`)).toBe(token);
    for (const header of [undefined, "", token, `Bearer ${VALID}`, `Bearer ${token} x`])
      expect(extractSessionToken(header)).toBeUndefined();
    expect(extractSessionToken(`Bearer tcps1.${"A".repeat(161)}`)).toBeUndefined();
    expect(extractLoginKey(`Bearer ${token}`)).toBeUndefined();
  });
});
