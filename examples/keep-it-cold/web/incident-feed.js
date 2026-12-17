import { eventId } from "./engine.js";

// Fictional team chat, derived from the same state that drives the fridge and map.
const COPY_EN = {
  first: ["Kitchen", "The fridge is set to 70°C. Can you get it cooling again before we open?"],
  traffic: ["Operations", "There are more alerts. Which event changed the setting?"],
  ice: ["Kitchen", "The ice cream melted. Can we still save the tuna?"],
  deployed: ["Engineering", "The app fix is deployed. It looks quiet for now."],
  again: ["Operations", "Back to 70°C. Lambda is running the old version. Check AWS history."],
  tuna: ["Head chef", "The tuna is no longer usable. What do we tell our guests?"],
  sns: ["Manager", "People are sharing screenshots of cancelled orders. What's happening?"],
  scoped: [
    "Operations",
    "The exposed IAM access key is inactive. Now restore the fixed Lambda version.",
  ],
};
export function teamMessages(s, language = "ja") {
  if (s.phase === "idle") return [];
  const rows = [
    {
      key: "first",
      icon: "🧑‍🍳",
      name: "厨房",
      text: "設定が70℃に。開店まで3分、冷やし直せる？",
      event: "EVT-00",
    },
  ];
  if (s.t >= 6 && s.appPolicy === "legacy")
    rows.push({
      key: "traffic",
      icon: "🛡️",
      name: "運用",
      text: "赤い通信が増えてる。どれが温度を書き換えた？",
    });
  if (s.food.ice.lost)
    rows.push({
      key: "ice",
      icon: "🍨",
      name: "厨房",
      text: "アイスが溶けた。マグロはまだ間に合う？",
    });
  if (s.appPolicy === "restricted")
    rows.push({
      key: "deployed",
      icon: "💻",
      name: "開発",
      text: "アプリの修正版が入った。いったん静かになったね。",
    });
  const back = s.checkpoints.find((x) => x.stage === "automation" && !x.blocked);
  if (back)
    rows.push({
      key: "again",
      icon: "🚨",
      name: "運用",
      text: "また70℃！ Lambdaが修正前に戻っている。AWSの変更履歴を見よう。",
      event: eventId(back.t),
    });
  if (s.food.tuna.lost)
    rows.push({
      key: "tuna",
      icon: "🍣",
      name: "料理長",
      text: "大間のマグロも出せない。予約のお客さんに何て言おう。",
    });
  if (s.missed >= 6)
    rows.push({
      key: "sns",
      icon: "📣",
      name: "店長",
      text: "取消のスクショが回ってる。厨房と運用、状況を教えて！",
    });
  if (s.exposedKeyDisabled)
    rows.push({
      key: "scoped",
      icon: "🛡️",
      name: "運用",
      text: "流出したIAMアクセスキーは無効にした。Lambdaは修正版に戻そう。",
    });
  return language === "en"
    ? rows.map((row) => {
        const [name, text] = COPY_EN[row.key];
        return { ...row, name, text };
      })
    : rows;
}
