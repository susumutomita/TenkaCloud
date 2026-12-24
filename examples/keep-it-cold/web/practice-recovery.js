// Put the saved state into words. It names what is done, not done or not
// verified, and never the command or the screen that would change it.
import { say } from "./language.js";

const stateOf = (value) => {
  if (value === null || value === undefined) return "unknown";
  return value ? "done" : "open";
};

function functionText({ telemetry, inventory }, text) {
  if (telemetry && !inventory)
    return text(
      "温度の計測は処理できるが、在庫検索に正しく応えていない。",
      "It handles temperature readings, but does not answer inventory searches correctly.",
    );
  if (inventory && !telemetry)
    return text(
      "在庫検索はできるが、温度の計測を仕様どおりに処理していない。",
      "It answers inventory searches, but does not handle temperature readings as specified.",
    );
  return text(
    "温度の計測も在庫検索も、仕様どおりに処理していない。",
    "It handles neither temperature readings nor inventory searches as specified.",
  );
}

function recoveryRows({ progress, target, detail }, text) {
  const unread = text("読み取れなかった。", "It could not be read.");
  const kitchen = progress.kitchen === null ? null : progress.kitchen && detail.open;
  const row = (id, label, value, done, open, unknown = unread) => {
    const state = stateOf(value);
    return { id, label, state, text: { done, open, unknown }[state] };
  };
  return [
    {
      title: text("封じ込め", "Containment"),
      rows: [
        row(
          "storage",
          text("S3の公開を止める設定", "S3 settings that block public access"),
          progress.storage,
          text("4項目すべて有効。", "All four settings are on."),
          text("無効の項目が残っている。", "At least one setting is still off."),
        ),
        row(
          "permissions",
          text("漏えいしたアクセスキー", "Exposed access key"),
          progress.permissions,
          text("無効になっている。", "It is inactive."),
          text("有効なまま。", "It is still active."),
        ),
      ],
    },
    {
      title: text("アプリの修正", "Application fix"),
      rows: [
        row(
          "app",
          text("Lambdaで動いている版", "Version running in Lambda"),
          progress.app,
          text(
            "温度の計測と在庫検索を、仕様どおりに処理している。",
            "It handles temperature readings and inventory searches as specified.",
          ),
          functionText(detail, text),
          text("動かして確かめられなかった。", "It could not be run and checked."),
        ),
      ],
    },
    {
      title: text("冷却と厨房", "Cooling and the kitchen"),
      rows: [
        row(
          "cooling",
          text("冷蔵庫の設定温度", "Refrigerator setting"),
          target === null ? null : target === 4,
          text("4℃に戻っている。", "It is back at 4°C."),
          text(`${target}℃になっている。`, `It is set to ${target}°C.`),
        ),
        row(
          "kitchen",
          text("厨房への温度通知", "Temperature notice to the kitchen"),
          kitchen,
          text(
            "温度が届き、営業の運用に戻っている。",
            "Readings arrive, and the kitchen is back in service.",
          ),
          progress.kitchen
            ? text(
                "温度は届くが、点検中の運用のまま。",
                "Readings arrive, but it is still in maintenance.",
              )
            : text("温度が届いていない。", "No reading arrives."),
          text("届いたか確かめられなかった。", "Delivery could not be checked."),
        ),
      ],
    },
  ];
}

function verdictTitle(progress, open, hints, text) {
  if (progress.service === true)
    return text(
      "復旧を確認しました。営業を再開できます。",
      "Recovery verified. The restaurant can reopen.",
    );
  if (!open)
    return text(
      "読み取れない項目があり、復旧したか判定できませんでした。もう一度確認してください。",
      "Something could not be read, so recovery could not be judged. Check again.",
    );
  return hints
    ? text(
        "まだ復旧していません。確認した結果は次のとおりです。",
        "Not recovered yet. This is what was found.",
      )
    : text("まだクリアしていません。", "Not cleared yet.");
}

/** Without hints the answer is only cleared, not cleared or could not be judged. */
export function recoveryReport(evidence, hints, language) {
  const text = (ja, en) => say(ja, en, language);
  const groups = recoveryRows(evidence, text);
  const open = groups.some(({ rows }) => rows.some(({ state }) => state === "open"));
  return {
    title: verdictTitle(evidence.progress, open, hints, text),
    groups: hints ? groups : [],
  };
}
