import { describe, expect, it } from "vitest";
import { divisionLocaleMessages } from "./division-locales";

describe("division locale messages", () => {
  it("keeps Japanese and English keys in parity", () => {
    expect(Object.keys(divisionLocaleMessages.ja).sort()).toEqual(
      Object.keys(divisionLocaleMessages.en).sort(),
    );
  });

  it("does not claim that AI use, the model or the spend is verified", () => {
    expect(divisionLocaleMessages.ja.rule_human).toContain("検知することはできません");
    expect(divisionLocaleMessages.en.rule_human).toContain("cannot detect");
    expect(divisionLocaleMessages.ja.conditions_note).toContain("確認できません");
    expect(divisionLocaleMessages.en.conditions_note).toContain("cannot verify");
  });
});
