const EVENT_ROW = /^EVT-\d+ (\d{2}:\d{2})｜(.+)$/;
// Each attack row carries a plain-language reason, so a non-specialist can tell it is a break-in.
const ATTACKS = [
  {
    pattern: /SQLインジェクション/,
    meaning:
      "在庫を探すための入力欄に、データベースへの命令がこっそり混ぜられた。その命令で、温度の設定が勝手に書き換えられた。",
  },
  {
    pattern: /承認した版と異なるLambda/,
    meaning:
      "運用ロールに残った一時的な権限で、冷蔵庫を動かすプログラムが別物にすり替えられた。そのプログラムが温度の設定を書き換えた。",
  },
];

export function logEntries(rows) {
  return rows.flatMap((row) => {
    const match = EVENT_ROW.exec(row);
    if (!match) return [];
    const attack = ATTACKS.find(({ pattern }) => pattern.test(match[2]));
    return [
      { time: match[1], text: match[2].split("｜").join("　"), attack: attack?.meaning ?? null },
    ];
  });
}

const OPERATION_TEXT = Object.freeze({
  login: "演習用のAWSにログイン",
  "app-fix": "アプリの修正版を反映",
  "bucket-private": "S3バケットを非公開に変更",
  "ops-fix": "IAMの一時ポリシーを解除",
  check: "本復旧の確認を実行",
});

export function operationEntries(operations, clockOf) {
  return operations.flatMap(({ t, action }) =>
    Object.hasOwn(OPERATION_TEXT, action)
      ? [{ time: clockOf(t), text: `あなた　${OPERATION_TEXT[action]}`, attack: null, mine: true }]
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
