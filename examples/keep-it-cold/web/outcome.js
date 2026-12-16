import { COLD, LIMIT, TICK_MS } from "./engine.js";

import { say } from "./language.js";

export function secondsRemaining(tick) {
  return Math.ceil((Math.max(0, LIMIT - tick) * TICK_MS) / 1000);
}

function clearTime(s) {
  if (s.phase !== "win") return null;
  const seconds = Math.floor((s.t * TICK_MS) / 1000);
  const minutes = Math.floor(seconds / 60);
  const remainder = String(seconds % 60).padStart(2, "0");
  return say(`${minutes}分${remainder}秒`, `${minutes}m ${remainder}s`);
}

function recoveredService(s) {
  const measured = s.twoRounds ? s.target === 4 : s.temp <= COLD && s.freezer <= -12;
  return s.verified && s.mode === "open" && !s.awaitingSample && measured;
}

function failureMessage(s, empty) {
  const cold = s.temp <= COLD && s.freezer <= -12;
  let failedMessage = say(
    "冷却、厨房の監視、正規の遠隔操作がすべて戻ると復旧です。",
    "Restore cooling, kitchen monitoring and authorized remote control to complete recovery.",
  );
  if (empty) {
    failedMessage = say(
      "冷却と監視は戻りましたが、出せる食材が足りません。",
      "Cooling and monitoring are back, but too little food is left to serve.",
    );
  } else if (cold) {
    failedMessage = say(
      "冷蔵庫は冷えていますが、厨房の監視と正規の遠隔操作まで復旧できたかは確認できませんでした。",
      "The refrigerator is cold, but monitoring and authorized remote control were not both verified.",
    );
  }
  if (s.twoRounds && (s.food?.gratin?.lost ?? 0) > 0)
    return `${failedMessage} ${say("大将「……グラタンだけは、こんがりしてうまかった。」", "Chef: At least the gratin came out golden.")}`;
  return failedMessage;
}

function observedCheck(s, index, fallback) {
  const value = s.practice ? s.practiceReadbacks?.[index] : undefined;
  return value === undefined ? fallback : value;
}

export function roundSummary(s) {
  if (s.phase !== "win" && s.phase !== "fail") return null;
  const win = s.phase === "win";
  const recovered = recoveredService(s);
  const empty = recovered && s.stock < 3;
  const failedTitle = empty
    ? say("冷却は復旧、営業は再開できない", "Cooling restored, but the restaurant cannot reopen")
    : say("復旧が間に合わなかった", "Recovery timed out");
  return {
    title: win ? say("営業を守った", "You kept the restaurant open") : failedTitle,
    message: win
      ? say(
          "厨房へ温度が届き、正規の担当者だけが操作できる状態に戻しました。",
          "The kitchen is receiving temperature readings again, and only authorized staff can operate the refrigerator.",
        )
      : failureMessage(s, empty),
    points: win ? s.score : 0,
    clearTime: clearTime(s),
    practiceUnchecked: s.practice === true && s.practiceEvidenceChecked !== true,
    checks: [
      ...(s.twoRounds
        ? [
            [
              say("Lambdaを修正版に戻した", "Restore the fixed Lambda code"),
              observedCheck(s, 0, s.appPolicy === "restricted" && !s.lambdaDrift),
            ],
            [
              say("S3の公開を止めた", "Block public access to S3"),
              observedCheck(s, 1, s.bucketPrivate),
            ],
            [
              s.practice
                ? say(
                    "流出したIAMアクセスキーを無効化した",
                    "Deactivate the exposed IAM access key",
                  )
                : say("IAMの一時ポリシーを解除した", "Remove the temporary IAM policy"),
              observedCheck(s, 2, s.opsPolicy === "scoped"),
            ],
          ]
        : [
            [
              say("閲覧担当からの設定変更を止めた", "Block changes by read-only staff"),
              s.appPolicy === "restricted",
            ],
            [
              say("運用の一時的な許可を解除した", "Remove temporary operations permissions"),
              s.opsPolicy === "scoped",
            ],
          ]),
      [
        say(
          "監視・冷却を戻し、正規操作を確認した",
          "Restore monitoring and cooling, and verify authorized control",
        ),
        observedCheck(s, 3, recovered),
      ],
      [
        say("提供できる食材を3食分以上残した", "Save enough food for at least three servings"),
        s.stock >= 3,
      ],
    ],
  };
}

export function connectionReadout(s) {
  const monitoring = s.mode !== "offline" && !s.awaitingSample;
  const age = Math.floor(((s.t - s.sample.t) * TICK_MS) / 1000);
  const waitingLabel =
    s.mode === "offline"
      ? say(`最終受信・更新停止（${age}秒前）`, `Updates stopped; last reading ${age}s ago`)
      : say("前回の値・新しい温度を受信待ち", "Last value shown; waiting for a new reading");
  return {
    monitoring,
    kitchen: `${s.sample.temp.toFixed(1)}℃`,
    cloud: `${s.appTarget}℃`,
    setPoint: `${s.target}℃`,
    sampleLabel: monitoring ? say("受信中", "Receiving readings") : waitingLabel,
  };
}

export function resultShareUrl(s, points) {
  if (s.phase !== "win" && s.phase !== "fail") return null;
  const intent = new URL("https://x.com/intent/tweet");
  const time = clearTime(s);
  const result = time
    ? say(
        `営業を守った！ ${points}点｜クリアタイム ${time}`,
        `I kept the restaurant open! ${points} points in ${time}.`,
      )
    : say(
        `営業を守れなかった（${points}点）。次は間に合わせたい。`,
        `I ran out of time (${points} points). Try Keep It Cold!`,
      );
  intent.searchParams.set(
    "text",
    say(
      `TenkaCloud「冷蔵庫を守れ」｜${result} #TenkaCloud`,
      `TenkaCloud Keep It Cold | ${result} #TenkaCloud`,
    ),
  );
  intent.searchParams.set("url", `https://tenkacloud.com/keep-it-cold/?lang=${say("ja", "en")}`);
  return intent.href;
}
