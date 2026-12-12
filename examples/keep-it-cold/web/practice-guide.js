// Point to the tool, not to the answer. Only observed game state changes the cue.
import { say } from "./language.js";

export function practiceGuide(state, language = "ja") {
  if (state.phase !== "running") return null;
  if (state.target !== 4) {
    return {
      showTerminal: true,
      text: say(
        "「ターミナル」で冷蔵庫を冷やそう。",
        "Open the Terminal to cool the refrigerator.",
        language,
      ),
    };
  }
  if (state.appPolicy !== "restricted") {
    return {
      showTerminal: false,
      text: say(
        "冷却中。設定が変わった原因を「ターミナル」で調べよう。",
        "Cooling now. Inspect the logs in Terminal to find what changed the setting.",
        language,
      ),
    };
  }
  return {
    showTerminal: false,
    text: say(
      "「AWS」で設定を確認し、再発を防ごう。",
      "Check the settings under AWS to prevent it happening again.",
      language,
    ),
  };
}
