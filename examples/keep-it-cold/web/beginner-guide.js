// Selector IDs point to the same controls players can use without the guide.
const cool = ["#sendCold", "冷蔵庫を4℃に戻す"];
function appRepair({ editorOpen, sourceReady }) {
  if (!editorOpen) return ["#editApp", "アプリのコードを開く"];
  return sourceReady
    ? ["#deployFile", "Lambdaに修正を反映する"]
    : ["#chooseBound", "修正案を入れる"];
}

function cloudRepair(s, second, ui) {
  if (second && !s.exposedKeyDisabled)
    return ["#iamPanel", "CloudTrailに記録されたキーをIAMで調べる"];
  if (second && !s.bucketPrivate) return ["[data-act='bucket-private']", "S3の公開を止める"];
  if (s.appPolicy !== "restricted" || s.lambdaDrift) return appRepair(ui);
  if (!second) return null;
  return s.target !== 4 ? cool : ["[data-act='check']", "本復旧を完了する"];
}

export function beginnerStep(s, lab, ui) {
  if (s.phase !== "running" || s.verified) return null;
  if (!s.localReset && s.target !== 4) return cool;
  if (!lab.app) return ["[data-read-log='cat logs/app.log']", "管理アプリのログを見る"];
  const second = s.checkpoints.some((entry) => entry.stage === "automation");
  if (second && !lab.ops) {
    return ["[data-read-log='cat logs/aws-changes.log']", "再発時の変更履歴を見る"];
  }
  if (second && !lab.preserved) return ["#awsEvidence", "再発時刻の変更イベントを調べる"];
  if (!ui.consoleOpen) return ["#mapCloud", "AWS演習コンソールを開く"];
  if (!lab.login) return ["#labLogin", "演習アカウントでログイン"];
  return cloudRepair(s, second, ui);
}
