const EVENT_ROW = /^EVT-\d+ (\d{2}:\d{2})｜(.+)$/;
// Each attack row carries a plain-language reason, so a non-specialist can tell it is a break-in.
const ATTACKS = [
  {
    pattern: /SQLインジェクション/,
    meaning:
      "在庫を探すための入力欄に、データベースへの命令がこっそり混ぜられた。その命令で、温度の設定が勝手に書き換えられた。",
  },
  {
    pattern: /Lambdaが修正前に戻り/,
    meaning:
      "公開S3に置かれていたIAMアクセスキーが流出。Lambdaが修正前の版へ戻り、最初と同じSQLインジェクションが再発した。",
  },
];

const EN_ATTACKS = [
  {
    pattern: /Lambda rolled back/,
    meaning:
      "An IAM access key exposed in a public S3 bucket was used to restore the old Lambda version. That brought back the original vulnerability.",
  },
  {
    pattern: /SQL injection detected/,
    meaning:
      "An inventory search was treated as a database instruction and changed the temperature setting.",
  },
];

export function logEntries(rows, language = "ja") {
  return rows.flatMap((row) => {
    const match = EVENT_ROW.exec(row);
    if (!match) return [];
    const attack = (language === "en" ? EN_ATTACKS : ATTACKS.toReversed()).find(({ pattern }) =>
      pattern.test(match[2]),
    );
    return [
      { time: match[1], text: match[2].split("｜").join("　"), attack: attack?.meaning ?? null },
    ];
  });
}

const OPERATION_TEXT = Object.freeze({
  login: "演習用のAWSにログイン",
  "app-fix": "アプリの修正版を反映",
  "bucket-private": "S3バケットを非公開に変更",
  "ops-fix": "流出したIAMアクセスキーを無効化",
  check: "本復旧の確認を実行",
});

const OPERATION_EN = {
  login: "Signed in to the AWS exercise",
  "app-fix": "Deployed the app fix",
  "bucket-private": "Made the S3 bucket private",
  "ops-fix": "Deactivated the exposed IAM access key",
  check: "Checked recovery",
};
export function operationEntries(operations, clockOf, language = "ja") {
  const labels = language === "en" ? OPERATION_EN : OPERATION_TEXT;
  const actor = language === "en" ? "You" : "あなた";
  return operations.flatMap(({ t, action }) =>
    Object.hasOwn(labels, action)
      ? [{ time: clockOf(t), text: `${actor}　${labels[action]}`, attack: null, mine: true }]
      : [],
  );
}
// Stable merge by "mm:ss": at the same time, recorded events come before the player's actions.
export function byTime(recorded, mine) {
  return [...recorded, ...mine]
    .map((entry, order) => ({ entry, order }))
    .sort((a, b) => a.entry.time.localeCompare(b.entry.time) || a.order - b.order)
    .map(({ entry }) => entry);
}
