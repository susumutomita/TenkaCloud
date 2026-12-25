import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";
import {
  COMPETITOR_ACCOUNT_ONBOARDING_URL,
  COMPETITOR_BOOTSTRAP_TEMPLATE_URL,
  COMPETITOR_ROLE_NAME,
} from "../../src/lib/competitor-bootstrap";

const REPOSITORY = "https://github.com/susumutomita/TenkaCloud/blob/main/";
const RAW = "https://raw.githubusercontent.com/susumutomita/TenkaCloud/main/";
// vitest runs in the app's directory.
const read = (path: string) => readFileSync(resolve("../..", path), "utf8");

it("links to files of this repository, without any of the competitor's values", () => {
  for (const [url, base] of [
    [COMPETITOR_ACCOUNT_ONBOARDING_URL, REPOSITORY],
    [COMPETITOR_BOOTSTRAP_TEMPLATE_URL, RAW],
  ]) {
    expect(url.startsWith(base)).toBe(true);
    expect(new URL(url).search).toBe("");
    expect(read(url.slice(base.length))).not.toBe("");
  }
});

it("suggests a role name that the bootstrap template accepts", () => {
  const template = read("infrastructure/templates/competitor-bootstrap.yaml");
  const pattern = /RoleName:\s+Type: String[^:]*Default:[^\n]*\n\s+AllowedPattern: "([^"]+)"/u.exec(
    template,
  )?.[1];
  expect(pattern).toBeDefined();
  expect(COMPETITOR_ROLE_NAME).toMatch(new RegExp(pattern as string, "u"));
});
