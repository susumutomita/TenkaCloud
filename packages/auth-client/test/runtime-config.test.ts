import { describe, expect, it } from "vitest";
import { isCognitoDomain, isHttpsUrl, isS3TemplateUrl } from "../src/runtime-config";

describe("isHttpsUrl (Issue #871)", () => {
  it("should accept an https URL", () => {
    expect(isHttpsUrl("https://api.example.com")).toBe(true);
  });

  it("should reject http URLs (mixed content / MITM defense)", () => {
    expect(isHttpsUrl("http://api.example.com")).toBe(false);
  });

  it("should reject malformed URLs without throwing", () => {
    expect(isHttpsUrl("not a url")).toBe(false);
    expect(isHttpsUrl("")).toBe(false);
  });
});

describe("isCognitoDomain (Issue #871)", () => {
  it("should accept https URLs hosted under .amazoncognito.com", () => {
    expect(isCognitoDomain("https://tenant.auth.ap-northeast-1.amazoncognito.com")).toBe(true);
  });

  it("should reject https URLs on unrelated hosts (Cognito allowlist)", () => {
    expect(isCognitoDomain("https://evil.example.com")).toBe(false);
  });

  it("should reject http URLs even when the host matches", () => {
    expect(isCognitoDomain("http://tenant.auth.ap-northeast-1.amazoncognito.com")).toBe(false);
  });

  it("should reject malformed URLs without throwing", () => {
    expect(isCognitoDomain("garbled")).toBe(false);
  });
});

describe("isS3TemplateUrl (Issue #3530)", () => {
  it("should accept the bucket URL the backend stack publishes, and the path style", () => {
    expect(
      isS3TemplateUrl(
        "https://my-bucket.s3.ap-northeast-1.amazonaws.com/competitor-bootstrap.yaml",
      ),
    ).toBe(true);
    expect(isS3TemplateUrl("https://s3.us-east-1.amazonaws.com/my-bucket/template.yaml")).toBe(
      true,
    );
  });

  it("should reject https URLs outside S3, including hosts that only look like it", () => {
    for (const url of [
      "https://evil.example.com/competitor-bootstrap.yaml",
      "https://b.s3.us-east-1.amazonaws.com.evil.example/competitor-bootstrap.yaml",
      "https://b.s3.us-east-1.amazonaws.com@evil.example/competitor-bootstrap.yaml",
      "https://execute-api.us-east-1.amazonaws.com/competitor-bootstrap.yaml",
    ]) {
      expect(isS3TemplateUrl(url)).toBe(false);
    }
  });

  it("should reject other protocols and malformed URLs without throwing", () => {
    // eslint-disable-next-line sonarjs/no-clear-text-protocols -- Rejected protocol fixture; never fetched.
    expect(isS3TemplateUrl("http://b.s3.us-east-1.amazonaws.com/t.yaml")).toBe(false);
    // eslint-disable-next-line sonarjs/code-eval -- Rejected protocol fixture; never evaluated.
    expect(isS3TemplateUrl("javascript:alert(1)")).toBe(false);
    expect(isS3TemplateUrl("garbled")).toBe(false);
  });
});
