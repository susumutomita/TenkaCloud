/** Which Git sources are refused before anything is fetched. */

import { describe, expect, it } from "bun:test";
import { parseGitSource } from "../git-source";

const FULL_SHA = "0123456789abcdef0123456789abcdef01234567";
const HTTPS_URL = "https://github.com/example/cloud-pack.git";

describe("parseGitSource (#2097)", () => {
  it("should accept an HTTPS URL with a full 40-hex commit and no subdir", () => {
    const result = parseGitSource({ url: HTTPS_URL, commit: FULL_SHA });
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.source.repositoryUrl).toBe(HTTPS_URL);
    expect(result.source.commit).toBe(FULL_SHA);
    expect(result.source.subdir).toBe("");
  });

  it("should reject a branch name as the commit before any fetch", () => {
    const result = parseGitSource({ url: HTTPS_URL, commit: "main" });
    expect(result.ok).toBe(false);
  });

  it("should reject a tag-like ref as the commit", () => {
    const result = parseGitSource({ url: HTTPS_URL, commit: "v1.2.3" });
    expect(result.ok).toBe(false);
  });

  it("should reject HEAD and floating refs as the commit", () => {
    expect(parseGitSource({ url: HTTPS_URL, commit: "HEAD" }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: "HEAD~1" }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: "refs/heads/main" }).ok).toBe(false);
  });

  it("should reject an abbreviated / short commit hash", () => {
    expect(parseGitSource({ url: HTTPS_URL, commit: "0123456" }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: FULL_SHA.slice(0, 39) }).ok).toBe(false);
  });

  it("should reject an over-long or non-hex commit", () => {
    expect(parseGitSource({ url: HTTPS_URL, commit: `${FULL_SHA}0` }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: "g".repeat(40) }).ok).toBe(false);
  });

  it("should reject a non-HTTPS scheme (ssh, git, http, file)", () => {
    expect(parseGitSource({ url: "ssh://git@github.com/x/y.git", commit: FULL_SHA }).ok).toBe(
      false,
    );
    expect(parseGitSource({ url: "git://github.com/x/y.git", commit: FULL_SHA }).ok).toBe(false);
    expect(parseGitSource({ url: "http://github.com/x/y.git", commit: FULL_SHA }).ok).toBe(false);
    expect(parseGitSource({ url: "file:///etc/passwd", commit: FULL_SHA }).ok).toBe(false);
    expect(parseGitSource({ url: "git@github.com:x/y.git", commit: FULL_SHA }).ok).toBe(false);
  });

  it("should reject credentials embedded in the URL (userinfo)", () => {
    expect(
      parseGitSource({ url: "https://user:pass@github.com/x/y.git", commit: FULL_SHA }).ok,
    ).toBe(false);
    expect(parseGitSource({ url: "https://token@github.com/x/y.git", commit: FULL_SHA }).ok).toBe(
      false,
    );
  });

  it("should reject a URL carrying a query string (e.g. ?token=...)", () => {
    expect(
      parseGitSource({ url: "https://github.com/x/y.git?token=secret", commit: FULL_SHA }).ok,
    ).toBe(false);
  });

  it("should reject a URL carrying a fragment", () => {
    expect(parseGitSource({ url: "https://github.com/x/y.git#frag", commit: FULL_SHA }).ok).toBe(
      false,
    );
  });

  it("should reject a subdir that escapes the repository root", () => {
    expect(parseGitSource({ url: HTTPS_URL, commit: FULL_SHA, subdir: "../etc" }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: FULL_SHA, subdir: "/abs" }).ok).toBe(false);
    expect(parseGitSource({ url: HTTPS_URL, commit: FULL_SHA, subdir: "a/../../b" }).ok).toBe(
      false,
    );
  });

  it("should normalize an accepted subdir to a POSIX relative path", () => {
    const result = parseGitSource({ url: HTTPS_URL, commit: FULL_SHA, subdir: "packs/cloud" });
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.source.subdir).toBe("packs/cloud");
  });
});
