// Guidance for the hint mode of the advanced exercise. It says what to check,
// where, and against what. It never holds a key ID, a correct value or a verdict.
import { say } from "./language.js";

const stages = [
  {
    title: ["初動：最初の異常を見つける", "First response: find the first abnormal event"],
    check: [
      "最後に正常だった時刻と、最初におかしくなった時刻。",
      "The last time everything was normal, and the first time something went wrong.",
    ],
    where: [
      "AWSコンソールの「CloudWatch」。ターミナルの logs フォルダーでも同じ記録を読める。",
      "CloudWatch in the AWS console. The logs folder in the terminal holds the same records.",
    ],
    compare: [
      "時刻と、そのとき記録された操作の種類。",
      "The time, and the kind of operation recorded at that time.",
    ],
    deeper: [
      "ロググループを開き、app.log を上から読む。正常な通知が最後に届いた時刻と、その後の最初の失敗をケースメモに書く。食材を守る冷却は、調査を待たずに進めてよい。",
      "Open the log group and read app.log from the top. Write down when the last normal notice was sent and what failed first after it. Cooling the food does not have to wait for the investigation.",
    ],
  },
  {
    title: ["AWS側の変更を調べる", "Look for changes on the AWS side"],
    check: [
      "最初の異常と同じ時間帯に、コードや設定を変えた操作があるか。",
      "Whether anything changed code or settings around the first abnormal event.",
    ],
    where: [
      "AWSコンソールの「CloudTrail」のイベント履歴。",
      "The event history of CloudTrail in the AWS console.",
    ],
    compare: [
      "時刻・対象・実行した人の3つがそろうか。いつもの作業と違う点はどこか。",
      "Whether the time, the target and the user all fit together, and what differs from routine work.",
    ],
    deeper: [
      "イベント名を開くと、発信元と、使われたアクセスキーが分かる。同じ関数への普段のデプロイと並べて比べる。キーのIDは、S3に残された報告ファイルとも照合する。記録が無いことは、起きていないことの証明にはならない。",
      "Open an event name to see its source and the access key it used. Compare it with a routine deployment of the same function. Match the key ID with the report file left in S3 as well. A missing record does not prove that nothing happened.",
    ],
  },
  {
    title: [
      "封じ込め：漏えい元と認証情報を別々に止める",
      "Contain: stop the leak and the credential separately",
    ],
    check: [
      "「漏えい元を閉じること」と「漏れた認証情報を止めること」は別の作業。それぞれ済んだか。",
      "Closing the source of the leak and stopping the leaked credential are separate tasks. Check each one.",
    ],
    where: [
      "「S3」のバケットのアクセス許可と、「IAM」のユーザーのアクセスキー。",
      "The bucket permissions in S3, and the user's access keys in IAM.",
    ],
    compare: [
      "イベント履歴で見つけたキーと、IAMで止めようとしているキー。止めると影響を受ける仕事も確かめる。",
      "The key you found in the event history and the key you are about to stop in IAM. Check which work stops with it.",
    ],
    deeper: [
      "キーは1つとは限らない。削除せずに無効化すると、後から調べ直せる。変更した後は画面を開き直して、保存された状態を読む。止めた対象と影響はケースメモに残す。",
      "The user may have more than one key. Deactivating a key, not deleting it, keeps it available for later investigation. After a change, reopen the page and read the saved state. Note what you stopped and what it affects.",
    ],
  },
  {
    title: ["復旧：正常な操作ができるか確かめる", "Recover: check that normal operations work"],
    check: [
      "「保存できたか」だけでなく、在庫検索と厨房への温度通知が実際に動くか。",
      "Not only whether a change was saved, but whether the inventory search and the kitchen temperature notice work.",
    ],
    where: [
      "「Lambda」の関数のコードとテスト、ターミナルの冷蔵庫、冷蔵庫画面の「復旧を確認」。",
      "The function's code and test in Lambda, the refrigerator in the terminal, and Verify recovery on the refrigerator screen.",
    ],
    compare: [
      "コードの先頭に書かれた仕様と、動いている版の結果。",
      "The specification at the top of the code, and what the running version returns.",
    ],
    deeper: [
      "コードを開き、仕様どおりに動かない部分を探す。デプロイしたら「テスト」で在庫検索と温度の読み取りを試す。厨房への通知には、冷蔵庫の設定温度と運用モードも関わる。ターミナルで fridge とだけ打つと、使える操作が分かる。",
      "Open the code and find what does not follow the specification. After you deploy, try an inventory search and a temperature reading in Test. The kitchen notice also depends on the refrigerator setting and the operating mode. Enter fridge alone in the terminal to see the available operations.",
    ],
  },
];

export const lastHintStage = stages.length - 1;

export function hintStage(index, language) {
  return Object.fromEntries(
    Object.entries(stages[index]).map(([key, [ja, en]]) => [key, say(ja, en, language)]),
  );
}

/** The stage a player has reached, from what the game observed them read or save. */
export function reachedHintStage(facts) {
  if (facts.contained) return 3;
  if (facts.trailRead) return 2;
  if (facts.cooled || facts.logsRead) return 1;
  return 0;
}

/** Guidance waits while the player types, edits or answers another dialog. */
export function playerIsBusy(document) {
  if (
    document.activeElement?.matches(
      "input, textarea, select, iframe, [contenteditable]:not([contenteditable=false])",
    )
  )
    return true;
  if (document.querySelector("dialog[open]:not(#toolOverlay)")) return true;
  return [...document.querySelectorAll('[role="dialog"]')].some(
    (dialog) => dialog.getClientRects().length > 0,
  );
}
