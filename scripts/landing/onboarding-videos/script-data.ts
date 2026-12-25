/**
 * #2707 P1 / #2711: オンボーディングドリルの 1 分 operation 動画の台本 (source of truth)。
 *
 * この module が「再撮影用の台本」そのもの。オンボーディング動画は YouTube 用の
 * 外部作業ディレクトリへ生成し、リポジトリには置かない。
 *
 * 設計制約:
 * - 音声なし・字幕 (スライド文字) だけで理解できること (#2696 の動画基準と同じ)
 * - ja が主、 en を各行に併記 (= 1 本の動画で両 locale を賄い、 videoUrl を locale
 *   分岐させない)
 * - チェックポイントコード `TC{...}` の実値は動画に出さない (実環境の画面で
 *   手順を踏んだ人にだけ現れる、 というドリルの構造を守る)
 * - 各動画は合計 50〜65 秒 (script-data.test.ts が機械検証する)
 */

export interface OnboardingSlide {
  /** 左上 badge。 "INTRO" / "STEP n" / "NOTE" / "GOAL"。 */
  readonly badge: string;
  /** スライド表示秒数 (crossfade 分は render 側で吸収)。 */
  readonly durationS: number;
  readonly titleJa: string;
  readonly titleEn: string;
  /** 箇条書き (ja/en は index で対応。 長さ不一致は test が落とす)。 */
  readonly bulletsJa?: readonly string[];
  readonly bulletsEn?: readonly string[];
  /**
   * mono の強調チップ (コマンド / マスク済みチェックポイント表示など)。
   * tone: "step" = 青 (操作), "goal" = 緑 (達成)。
   */
  readonly code?: { readonly text: string; readonly tone: "step" | "goal" };
}

export interface OnboardingVideo {
  /** YouTube 公開前のローカル編集用 ID。 */
  readonly problemId: string;
  readonly titleJa: string;
  readonly titleEn: string;
  readonly slides: readonly OnboardingSlide[];
}

/** マスク表示 (実値は実環境の画面にだけ現れる)。 */
const MASKED_CODE = "TC{ ****** }";

export const ONBOARDING_VIDEOS: readonly OnboardingVideo[] = [
  {
    problemId: "what-is-tenkacloud",
    titleJa: "TenkaCloud とは?",
    titleEn: "What is TenkaCloud?",
    slides: [
      {
        badge: "INTRO",
        durationS: 7.5,
        titleJa: "TenkaCloud とは? を、触って知る",
        titleEn: "Learn what TenkaCloud is — by playing it",
        bulletsJa: ["説明を読むのではなく、1 問解く", "登録不要・ブラウザだけ・約 3 分"],
        bulletsEn: ["Don't read the pitch — solve one quest", "No signup, browser only, ~3 min"],
      },
      {
        badge: "STEP 1",
        durationS: 7.5,
        titleJa: "本物のクラウドの上で競技する",
        titleEn: "Compete on the real cloud",
        bulletsJa: ["「ローカルでは動く」を本番品質へ鍛える", "答えは本文の太字にある"],
        bulletsEn: ['From "works locally" to production-grade', "The answer is bold in the text"],
      },
      {
        badge: "STEP 2",
        durationS: 7.5,
        titleJa: "Battle と Challenge",
        titleEn: "Battle and Challenge",
        bulletsJa: ["リアルタイム対戦 = Battle", "自分のペースで挑む = Challenge"],
        bulletsEn: ["Real-time head-to-head = Battle", "Self-paced = Challenge"],
      },
      {
        badge: "STEP 3",
        durationS: 8.5,
        titleJa: "どこで動かす?",
        titleEn: "Where will you run it?",
        bulletsJa: [
          "ローカル — AWS 不要。Docker / Codespaces で動く",
          "Cloud — 複数の組織で使う共有サービス",
          "共有サービスは Cloudflare Workers と Turso",
          "どれを選んでも正解",
        ],
        bulletsEn: [
          "Local — no AWS; runs on Docker / Codespaces",
          "Cloud — a shared service on Cloudflare Workers and Turso",
          "Docker exercises: Local; AWS exercises: Cloud",
          "Any choice is correct",
        ],
      },
      {
        badge: "STEP 4",
        durationS: 8,
        titleJa: "flag を提出してみる",
        titleEn: "Submit your first flag",
        bulletsJa: ["練習用 flag は本文に印字済み", "貼るだけで +100 pt — 採点を初体験"],
        bulletsEn: [
          "The practice flag is printed in the text",
          "Paste it for +100 pt — first taste of scoring",
        ],
        code: { text: MASKED_CODE, tone: "step" },
      },
      {
        badge: "GOAL",
        durationS: 9,
        titleJa: "クリアで次の問題が開く",
        titleEn: "Clearing unlocks the next quest",
        bulletsJa: [
          "次は「WordPress問題を自分のパソコンで試す」",
          "AWS なしで遊ぶなら「ローカルモードで遊ぶ」も",
        ],
        bulletsEn: [
          'Next: "Try the WordPress problem on your computer"',
          'No AWS yet? "Play local mode" awaits too',
        ],
      },
    ],
  },
  {
    problemId: "play-local-mode",
    titleJa: "ローカルモードで遊ぶ",
    titleEn: "Play local mode",
    slides: [
      {
        badge: "INTRO",
        durationS: 7,
        titleJa: "ローカルモードで遊ぶ",
        titleEn: "Play local mode",
        bulletsJa: [
          "AWS なしで本物の問題コンテナを動かす",
          "Docker のあるマシンか Codespaces で起動",
        ],
        bulletsEn: [
          "Real problem containers, no AWS account",
          "Any Docker machine — or Codespaces",
        ],
      },
      {
        badge: "STEP 1",
        durationS: 7.5,
        titleJa: "ローカルモードを起動",
        titleEn: "Start local mode",
        bulletsJa: ["Docker を起動(Codespaces なら不要)", "TenkaCloud リポジトリで make local"],
        bulletsEn: ["Start Docker (skip on Codespaces)", "Run make local in the TenkaCloud repo"],
      },
      {
        badge: "STEP 2",
        durationS: 7.5,
        titleJa: "ready 表示で Portal を確認",
        titleEn: "Find the Portal in the ready output",
        bulletsJa: ["Participant Portal ... 5175", "それがチェックポイント 1 の答え"],
        bulletsEn: ["Participant Portal ... 5175", "That is the answer to checkpoint 1"],
      },
      {
        badge: "STEP 3",
        durationS: 7.5,
        titleJa: "大会・チームを準備する",
        titleEn: "Prepare an event and teams",
        bulletsJa: ["開催者が問題を選び jobs を準備", "Schedule から大会を開始"],
        bulletsEn: [
          "Organizer selects problems and prepares jobs",
          "Start the event from Schedule",
        ],
      },
      {
        badge: "STEP 4",
        durationS: 7,
        titleJa: "そのコマンドがチェックポイント 2 の答え",
        titleEn: "That command is also checkpoint 2's answer",
        bulletsJa: ["Step 1 で打った `make local` をそのまま提出", "別の問題を解く必要はない"],
        bulletsEn: [
          "Submit the `make local` you already typed in Step 1",
          "No extra problem to solve",
        ],
      },
      {
        badge: "STEP 5",
        durationS: 7,
        titleJa: "チームキーで問題を開始",
        titleEn: "Start your exercise with the team key",
        bulletsJa: ["参加者 URL とチームキーでログイン", "Start / resume で Docker 問題を起動"],
        bulletsEn: [
          "Sign in with the participant URL and team key",
          "Start / resume launches the Docker exercise",
        ],
      },
      {
        badge: "GOAL",
        durationS: 8,
        titleJa: "デモポータルに貼って +100 pt",
        titleEn: "Paste it in the demo portal for +100 pt",
        bulletsJa: ["仕上げは「独自問題を追加する」", "解く側から、作る側へ"],
        bulletsEn: ['Finish with "Add your own challenge"', "From solver to author"],
      },
    ],
  },
];

/**
 * #2696 P1: LP / README 用の 30 秒プロダクト動画 (問題冒頭の operation 動画とは別物)。
 * 実効尺 (crossfade 控除後) を 30 秒以内に収める (render.test.ts が機械検証)。
 * 現行ファネル (#2711: 1 問カード → チュートリアル → Cloud) に合わせた構成。
 */
export const LP_VIDEO: OnboardingVideo = {
  problemId: "tenkacloud-30s",
  titleJa: "30 秒でわかる TenkaCloud",
  titleEn: "TenkaCloud in 30 seconds",
  slides: [
    {
      badge: "INTRO",
      durationS: 4.5,
      titleJa: "本物のクラウド演習を、遊ぶか。開催するか。",
      titleEn: "Real cloud drills — play them, or host them",
      bulletsJa: ["クラウドエンジニアの、天下一武道会", "OSS · Apache 2.0"],
      bulletsEn: ["The cloud engineer's Tenka-Ichi", "Open source · Apache 2.0"],
    },
    {
      badge: "PLAY",
      durationS: 5.5,
      titleJa: "まず遊ぶ — AWS 不要",
      titleEn: "Play first — no AWS",
      bulletsJa: [
        "LP の「最初の 1 問」から登録不要で開始",
        "チュートリアルを解きながら製品がわかる",
      ],
      bulletsEn: ["Start from the first quest — no signup", "Learn the product by solving it"],
    },
    {
      badge: "SCORE",
      durationS: 5.5,
      titleJa: "解いて、提出して、得点",
      titleEn: "Solve, submit, score",
      bulletsJa: ["flag 提出で +100 pt、スコアボードが動く", "詰まったらヒント (ペナルティなし)"],
      bulletsEn: ["Flags score +100 pt; the board moves live", "Hints are penalty-free"],
    },
    {
      badge: "LOCAL",
      durationS: 5.5,
      titleJa: "本物の問題コンテナも、AWS なしで",
      titleEn: "Real problem containers, still no AWS",
      bulletsJa: ["make local → 大会とチームを作成", "Start / resume で Docker 問題を開始"],
      bulletsEn: [
        "make local → create an event and teams",
        "Start / resume launches Docker exercises",
      ],
    },
    {
      badge: "HOST",
      durationS: 5.5,
      titleJa: "Local / Cloud でイベントを開く",
      titleEn: "Host with Local or Cloud",
      bulletsJa: [
        "Local: Bun + SQLite / Cloud: Lambda + 選べる DB",
        "参加者 URL とチームキーを配布",
      ],
      bulletsEn: [
        "Local: Bun + SQLite / Cloud: Lambda + your DB",
        "Share the participant URL and team key",
      ],
    },
    {
      badge: "GOAL",
      durationS: 3.5,
      titleJa: "tenkacloud.com",
      titleEn: "tenkacloud.com",
      bulletsJa: ["今すぐ 1 問解く", "AWS でイベントを開く"],
      bulletsEn: ["Solve your first quest now", "Host your own event on AWS"],
    },
  ],
};
