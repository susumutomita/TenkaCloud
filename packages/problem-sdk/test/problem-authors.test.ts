import { describe, expect, it } from "vitest";
import { isProblemAuthors } from "../src/problem-authors.js";

describe("explicit public author credits", () => {
  it("accepts Japanese, long names, multiple authors and names without links", () => {
    expect(isProblemAuthors([])).toBe(true);
    expect(
      isProblemAuthors([
        { name: "山田 太郎", profileUrl: "https://example.com/profile?q=1#bio" },
        { name: "共同作者".repeat(100) },
        { name: "author", profileUrl: "http://example.com" },
      ]),
    ).toBe(true);
  });
  it.each([
    [undefined],
    [null],
    [{}],
    ["author"],
    [[null]],
    [[[]]],
    [[{}]],
    [[{ name: 1 }]],
    [[{ name: " " }]],
    [[{ name: "author", email: "private" }]],
  ])("rejects %j", (value) => {
    expect(isProblemAuthors(value)).toBe(false);
  });
  it.each([
    ["javascript", "alert(1)"].join(":"),
    "data:text/html,evil",
    "file:///tmp/x",
    "//example.com",
    "/profile",
    "https://user:password@example.com",
    "https://example.com/ a",
    "https://example.com/\\evil",
    "https:///example.com",
    "https://",
    "https://example.com:99999",
    "https://example.com:000000",
    "https://example.com:",
    "https://@example.com",
    "https://example.com:abc",
    "https://example.com/\n",
  ])("rejects the unsafe URL %s", (profileUrl) => {
    expect(isProblemAuthors([{ name: "作者", profileUrl }])).toBe(false);
  });
});
