// Every guided step names where its control lives, what to press, and why it matters.
const READOUT = "画面上の温度表示にある";
const tab = (name) => `「${name}」タブで、`;
const HINTS = new Map([
  [
    "#sendCold",
    [
      READOUT,
      "「冷蔵庫を4℃に戻す」を押そう。",
      "このままだと庫内が温まり、寿司ネタが傷んでしまうから。",
    ],
  ],
  [
    "[data-read-log='cat logs/app.log']",
    [
      tab("ログ"),
      "「アプリの履歴を見る」を押して、誰が温度を変えたか調べよう。",
      "冷やしても、変えた原因を止めないとまた70℃にされるから。",
    ],
  ],
  [
    "[data-read-log='cat logs/aws-changes.log']",
    [
      tab("ログ"),
      "「AWSの履歴を見る」を押して、また温度を変えた原因を調べよう。",
      "アプリの穴は塞いだのに変えられた。別の入口が使われているから。",
    ],
  ],
  [
    "#mapCloud",
    [
      "",
      "原因がわかった。「AWS」タブを開いて、直しに行こう。",
      "原因はAWSで動くアプリにあり、直す操作はAWSタブでするから。",
    ],
  ],
  [
    "#labLogin",
    [
      tab("AWS"),
      "「ログイン」を押して、演習用のAWSに入ろう。",
      "ログインしないと、設定を直せないから。",
    ],
  ],
  [
    "#editApp",
    [
      tab("AWS"),
      "「アプリのコードを開く」を押して、原因のコードを見よう。",
      "温度を勝手に変えられた穴は、在庫検索のコードにあるから。",
    ],
  ],
  [
    "#chooseBound",
    [
      tab("AWS"),
      "開いたコードの下にある「修正案を入れる」を押そう。",
      "入力をただの文字として扱えば、命令を混ぜ込まれなくなるから。",
    ],
  ],
  [
    "#deployFile",
    [
      tab("AWS"),
      "コードの下にある「修正版を反映」を押して、直したコードを動かそう。",
      "直しても反映しないと、動いているアプリは古いままだから。",
    ],
  ],
  [
    "[data-act='bucket-private']",
    [
      tab("AWS"),
      "「S3 バケットを非公開にする」を押そう。",
      "調査記録を保管するバケットに、不要な公開を許す必要はないから。",
    ],
  ],
  [
    "#fixOps",
    [
      tab("AWS"),
      "「一時ポリシーを解除する」を押そう。",
      "運用ロールに残った一時的な変更権限は、S3の設定だけでは消えないから。",
    ],
  ],
  [
    "[data-act='check']",
    [
      tab("AWS"),
      "「本復旧を完了する」を押して、直ったか確かめよう。",
      "全部直ったと確かめられれば、安心して営業を続けられるから。",
    ],
  ],
]);
export const WAITING_HINT = {
  text: "「ログ」タブを開いて、また何か起きないか見張っていよう！",
  why: "なぜ：いま直すものはないけれど、犯人はまた別の入口から温度を変えてくるかもしれないから。",
};
export const DONE_HINT = { text: "対処はすべて完了。終了まで冷蔵庫を見守ろう。", why: "" };

// After the unapproved Lambda update, the source is still the fixed one; only redeploying restores it.
const DRIFT_HINTS = new Map([
  [
    "#editApp",
    [
      tab("AWS"),
      "「アプリのコードを開く」を押して、直したコードが無事か確かめよう。",
      "動いているLambdaが承認した版から別の版に変わったから。",
    ],
  ],
  [
    "#deployFile",
    [
      tab("AWS"),
      "コードの下にある「修正版を反映」を押して、すり替えられたLambdaを直した版に戻そう。",
      "一時ポリシーを解除しても、すり替えられた版は動いたまま。反映し直して初めて元に戻るから。",
    ],
  ],
]);

export function nextHint(step, s) {
  if (s.verified) return DONE_HINT;
  const hint = step && ((s.lambdaDrift && DRIFT_HINTS.get(step[0])) || HINTS.get(step[0]));
  if (!hint) return WAITING_HINT;
  const [place, action, why] = hint;
  return { text: `${place}${action}`, why: `なぜ：${why}` };
}
export const hintedSelectors = () => [...HINTS.keys()];
export const swapHintCount = () => DRIFT_HINTS.size;
