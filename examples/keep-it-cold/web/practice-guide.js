// Point to the tool, not to the answer. Only observed game state changes the cue.
export function practiceGuide(state) {
  if (state.phase !== "running") return null;
  if (state.target !== 4) {
    return { showTerminal: true, text: "「ログ」のターミナルから、冷蔵庫を冷やそう。" };
  }
  if (state.appPolicy !== "restricted") {
    return { showTerminal: false, text: "冷却中。設定が変わった原因を「ログ」で調べよう。" };
  }
  return { showTerminal: false, text: "「AWS」で設定を確認し、再発を防ごう。" };
}
