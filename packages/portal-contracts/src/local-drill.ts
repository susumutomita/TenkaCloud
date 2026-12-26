/**
 * Issue #2707: 「ローカルモードで遊ぶ」 オンボーディングドリルのチェックポイント契約。
 *
 * LP デモポータルの 2 問目。 学習者が Codespaces
 * (または `make local`) でローカルプレイを実際に起動したことの証明として、 起動コマンド
 * そのもの (`make local`) を demo portal へ提出して得点する。
 *
 * 当初は固定入門ドリル sqli-demo の初クリアで writeup 末尾に現れるチェックポイント
 * コードを提出する設計だったが、 「ローカルモードを起動できたか」 の確認に
 * セキュリティ問題を 1 問解く要求を挟むのは checkpoint 1 (Portal port) と趣旨が
 * 重複するうえ手順として重い、 という判断で起動コマンド自体の入力に単純化した
 * (2026-07-21)。 sqli-demo は普通の local-play 問題として引き続き遊べるが、 この
 * チェックポイントとはもう連動しない。
 *
 * **意図的に公開** のオンボーディング用コード (競技 flag ではない)。
 */

export const LOCAL_DRILL_PROBLEM_ID = "play-local-mode";

/** ローカルモードを起動したコマンド。 checkpoint 2 の正解 (代表例。 実際は複数の書き方を許容する)。 */
export const LOCAL_DRILL_LAUNCH_COMMAND = {
  flagId: "first-score",
  code: "make local",
} as const;

/**
 * 実際に checkpoint 1 (Portal port) を満たせる = portal ごと起動する書き方をすべて許容する。
 * 実行ファイルだけを受け取った人は `make` を使わず、`./tenkacloud` で起動する。
 */
const ACCEPTED_LAUNCH_COMMANDS = [
  LOCAL_DRILL_LAUNCH_COMMAND.code,
  "tenkacloud",
  "tenkacloud start",
  "./tenkacloud",
  "./tenkacloud start",
] as const;

/**
 * 前後の空白・大文字小文字・連続空白は許容する (= 初見者のコピー&ペースト揺れで弾かない。
 * `make local` のような複数語のコードも二重スペースで弾かない)。
 */
function matchesCheckpointCode(code: string, submitted: string): boolean {
  const normalize = (value: string) => value.trim().replace(/\s+/g, " ").toUpperCase();
  return normalize(submitted) === normalize(code);
}

/** 提出値が「ローカルモード起動コマンド」チェックポイントと一致するか (空白・大文字小文字は許容)。 */
export function matchesLocalDrillLaunchCommand(submitted: string): boolean {
  return ACCEPTED_LAUNCH_COMMANDS.some((command) => matchesCheckpointCode(command, submitted));
}
