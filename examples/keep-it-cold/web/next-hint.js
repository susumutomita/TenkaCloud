// Every guided step names where its control lives, what to press, and why it matters.
const READOUT = "画面上の温度表示にある";
const tab = (name) => `「${name}」タブで、`;
const HINTS = new Map([
  [
    "#sendCold",
    [
      READOUT,
      "「冷蔵庫を4℃に戻す」を押そう。",
      "このままだと庫内が温まり、寿司ネタが使えなくなってしまうから。",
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
    "#saveAwsEvidence",
    [
      tab("ログ"),
      "Lambdaを変更したキーIDと、S3にあったキーIDを見比べ、共通するIDを選び、「この証拠を演習記録に残す」を押そう。",
      "変更前に、何を根拠に対処するか残すためだから。",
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
      "アクセスキーが入っていた保管場所を、外から見えなくするためだから。",
    ],
  ],
  [
    "#fixOps",
    [
      tab("AWS"),
      "「流出したアクセスキーを無効にする」を押そう。",
      "S3を閉じても、すでに持ち出された鍵は使えてしまうから。",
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
      "鍵を無効にしても、修正前に戻されたLambdaは動いたまま。反映し直して初めて元に戻るから。",
    ],
  ],
]);

const ENGLISH = new Map([
  [
    "#sendCold",
    [
      "Select “Set the refrigerator to 4°C” next to the temperature.",
      "If the fridge keeps warming up, the sushi ingredients will become unusable.",
    ],
  ],
  [
    "[data-read-log='cat logs/app.log']",
    [
      "In Logs, select “View app history”.",
      "Cooling the fridge doesn't stop someone from changing the setting again.",
    ],
  ],
  [
    "[data-read-log='cat logs/aws-changes.log']",
    [
      "In Logs, select “View AWS history”.",
      "The setting changed even after you fixed the app. Look for what changed in AWS.",
    ],
  ],
  [
    "#saveAwsEvidence",
    [
      "In Logs, compare the key ID in the Lambda change with the ID found in S3, select the matching ID, and save the evidence.",
      "Save what you found before changing AWS settings.",
    ],
  ],
  [
    "#mapCloud",
    ["Open the AWS tab.", "The app runs in AWS, and that's where you can deploy the fix."],
  ],
  ["#labLogin", ["In AWS, select “Sign in”.", "You need the exercise account to make changes."]],
  ["#editApp", ["In AWS, select “Open app code”.", "The flaw is in the inventory search."]],
  [
    "#chooseBound",
    [
      "Below the code, select “Apply suggested fix”.",
      "Treating the search term as data keeps it separate from database instructions.",
    ],
  ],
  [
    "#deployFile",
    [
      "Below the code, select “Deploy the fix”.",
      "Editing the code doesn't change the version that is running.",
    ],
  ],
  [
    "[data-act='bucket-private']",
    [
      "In AWS, select “Make the S3 bucket private”.",
      "This keeps outsiders from reading the files in the bucket.",
    ],
  ],
  [
    "#fixOps",
    [
      "In AWS, select “Deactivate the exposed access key”.",
      "Making S3 private doesn't deactivate a key that has already leaked.",
    ],
  ],
  [
    "[data-act='check']",
    [
      "In AWS, select “Verify recovery”.",
      "Check that the fridge and kitchen monitoring are working again.",
    ],
  ],
]);
const ENGLISH_DRIFT = new Map([
  [
    "#editApp",
    [
      "In AWS, select “Open app code” to review your fix.",
      "The running Lambda was rolled back, but your fixed code is still here.",
    ],
  ],
  [
    "#deployFile",
    [
      "Below the code, select “Deploy the fix” again.",
      "Deactivating the key stops its use but doesn't restore the fixed version.",
    ],
  ],
]);
const englishHint = ([text, why]) => ({ text, why: `Why: ${why}` });
function nextHintEnglish(step, s) {
  if (s.verified)
    return { text: "Recovery is complete. Keep an eye on the refrigerator.", why: "" };
  const id = step?.[0];
  return englishHint(
    (id && ((s.lambdaDrift && ENGLISH_DRIFT.get(id)) || ENGLISH.get(id))) ?? [
      "Open Logs and watch for another change.",
      "The first flaw is fixed, but there may be another way to change the setting.",
    ],
  );
}

export function nextHint(step, s, language = "ja") {
  if (language === "en") return nextHintEnglish(step, s);
  if (s.verified) return DONE_HINT;
  const hint = step && ((s.lambdaDrift && DRIFT_HINTS.get(step[0])) || HINTS.get(step[0]));
  if (!hint) return WAITING_HINT;
  const [place, action, why] = hint;
  return { text: `${place}${action}`, why: `なぜ：${why}` };
}
export const hintedSelectors = () => [...HINTS.keys()];
export const swapHintCount = () => DRIFT_HINTS.size;
