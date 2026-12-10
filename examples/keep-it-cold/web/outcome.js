import { COLD, LIMIT, TICK_MS } from "./engine.js";

export function secondsRemaining(tick) {
  return Math.ceil((Math.max(0, LIMIT - tick) * TICK_MS) / 1000);
}

function clearTime(s) {
  if (s.phase !== "win") return null;
  const seconds = Math.floor((s.t * TICK_MS) / 1000);
  return `${Math.floor(seconds / 60)}分${String(seconds % 60).padStart(2, "0")}秒`;
}

function recoveredService(s) {
  const measured = s.twoRounds ? s.target === 4 : s.temp <= COLD && s.freezer <= -12;
  return s.verified && s.mode === "open" && !s.awaitingSample && measured;
}

export function roundSummary(s) {
  if (s.phase !== "win" && s.phase !== "fail") return null;
  const win = s.phase === "win";
  const recovered = recoveredService(s);
  const empty = recovered && s.stock < 3;
  const failedTitle = empty ? "冷却は復旧、営業は再開できない" : "復旧が間に合わなかった";
  const failedMessage = empty
    ? "冷却と監視は戻りましたが、出せる食材が足りません。"
    : "冷却、厨房の監視、正規の遠隔操作がすべて戻ると復旧です。";
  const failure = s.twoRounds
    ? `${failedMessage} 大将「……グラタンだけは、こんがりしてうまかった。」`
    : failedMessage;
  return {
    title: win ? "営業を守った" : failedTitle,
    message: win ? "厨房へ温度が届き、正規の担当者だけが操作できる状態に戻しました。" : failure,
    points: win ? s.score : 0,
    clearTime: clearTime(s),
    checks: [
      ...(s.twoRounds
        ? [
            ["Lambdaを修正版に戻した", s.appPolicy === "restricted" && !s.lambdaDrift],
            ["S3の公開を止めた", s.bucketPrivate],
            [
              s.practice ? "一時ポリシーを解除した" : "漏れたキーを無効にした",
              s.opsPolicy === "scoped",
            ],
          ]
        : [
            ["閲覧担当からの設定変更を止めた", s.appPolicy === "restricted"],
            ["運用の一時的な許可を解除した", s.opsPolicy === "scoped"],
          ]),
      ["監視・冷却を戻し、正規操作を確認した", recovered],
      ["提供できる食材を3食分以上残した", s.stock >= 3],
    ],
  };
}

export function connectionReadout(s) {
  const monitoring = s.mode !== "offline" && !s.awaitingSample;
  const age = Math.floor(((s.t - s.sample.t) * TICK_MS) / 1000);
  const waitingLabel =
    s.mode === "offline" ? `最終受信・更新停止（${age}秒前）` : "前回の値・新しい温度を受信待ち";
  return {
    monitoring,
    kitchen: `${s.sample.temp.toFixed(1)}℃`,
    cloud: `${s.appTarget}℃`,
    setPoint: `${s.target}℃`,
    sampleLabel: monitoring ? "受信中" : waitingLabel,
  };
}

export function resultShareUrl(s, points) {
  if (s.phase !== "win" && s.phase !== "fail") return null;
  const intent = new URL("https://x.com/intent/tweet");
  const time = clearTime(s);
  const result = time
    ? `営業を守った！ ${points}点｜クリアタイム ${time}`
    : `営業を守れなかった（${points}点）。次は間に合わせたい。`;
  intent.searchParams.set("text", `TenkaCloud「冷蔵庫を守れ」｜${result} #TenkaCloud`);
  intent.searchParams.set("url", "https://tenkacloud.com/keep-it-cold/?lang=ja");
  return intent.href;
}
