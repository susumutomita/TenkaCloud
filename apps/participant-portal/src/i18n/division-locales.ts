/** Issue #3591: 部門を分けた大会 (ローカル開催のみ) で使う辞書。i18n composition root で合成する。 */
export const divisionLocaleMessages = {
  ja: {
    name_human: "人間オンリー",
    name_pair: "AIと人間のタッグ",
    name_ai: "AIのみ",
    header: "部門: {name}",
    rule_human:
      "人だけが操作します。この部門のチームにはAIエージェント用のキーがありません。自分の端末で動くAIツールを、この大会の仕組みで検知することはできません。",
    rule_pair: "人とAIエージェントの両方が操作できます。開催中も、人がAIに指示や承認を出せます。",
    rule_ai:
      "開始前に、人がAIエージェントへの指示を1回だけ送れます。開始後に操作できるのはAIエージェントだけです。追加の指示や承認、人による操作はできません。",
    actor_label: "サインイン中のキー",
    actor_human: "人間用（チームログインキー）",
    actor_agent: "AIエージェント用",
    model_label: "AIモデル（主催者が指定）",
    budget_label: "予算（主催者が指定）",
    conditions_note:
      "モデルと予算は全チーム共通の約束です。実際に使ったモデルや金額は、この大会の仕組みでは確認できません。",
    read_only_header: "この部門では、人は閲覧だけできます",
    read_only_body:
      "操作はチームのAIエージェントが行います。環境へのアクセスやエンドポイントの登録は、この画面からはできません。",
    agent_read_only_header: "今は閲覧だけできます",
    agent_read_only_body: "AIエージェントが操作できるのは、大会の開催中だけです。",
    instruction_header: "AIエージェントへの指示",
    instruction_hint:
      "送れるのは開始前の1回だけです。送信後の変更や取り消しはできません。AIエージェントは開始後に読めます。",
    instruction_label: "指示の本文",
    instruction_count: "{count} / {max} 文字",
    instruction_send: "内容を確認して送信",
    instruction_confirm_header: "この指示を送信しますか？",
    instruction_confirm_body:
      "送信できるのは1回だけです。送信後は、変更も取り消しも追加の指示もできません。",
    instruction_confirm_send: "送信する",
    instruction_cancel: "戻って直す",
    instruction_sent_at: "送信済み: {time}",
    instruction_hidden: "送信済みです。AIエージェントは開始後に本文を読めます。",
    instruction_none: "指示は送られていません。",
    instruction_missed: "指示は送られませんでした。開始後に送ることはできません。",
    instruction_error_closed: "大会が始まったため、指示を送れません。",
    instruction_error_sent: "このチームの指示は、すでに送信されています。",
    instruction_error_invalid: "使えない文字が含まれているか、長すぎます。本文を確認してください。",
    recovery_header: "復旧の判定",
    recovery_description:
      "大会の仕組みが1分ごとに全サービスの応答を確かめ、直近の{required}分が続けて正常なら「復旧」と判定します。得点とは別の結果です。",
    recovery_minutes: "連続して正常: {healthy} / {required} 分",
    verdict_recovered: "復旧",
    verdict_unstable: "不安定",
    verdict_down: "停止中",
    verdict_insufficient: "観測が不足",
    verdict_violation: "判定できません",
    detail_recovered: "全サービスが必要な時間、続けて正常に応答しました。",
    detail_unstable: "今は応答していますが、途中で停止したか、環境が作り直されました。",
    detail_down: "直近の1分に、応答しなかったサービスがあります。",
    detail_insufficient:
      "判定に必要な分の観測がそろっていません。観測が始まるのは、全エンドポイントを登録し、全サービスが一度正常に応答してからです。",
    detail_violation: "自チームの環境ではないサーバーの記録があります。主催者に知らせてください。",
    scoreboard_header: "{name}の順位（{count}チーム）",
    scoreboard_note: "順位は部門ごとに分かれています。違う部門の順位は比べられません。",
    endpoint_description:
      "チームに用意されたサーバーのURLを登録します。別のサーバーは登録できません。https:// または http:// から始まるURLを入力してください。",
    timeline_label: "表示する部門",
    timeline_description: "{name}の{count}チームを表示",
  },
  en: {
    name_human: "Humans only",
    name_pair: "Human and AI pair",
    name_ai: "AI only",
    header: "Division: {name}",
    rule_human:
      "Only people operate. Teams in this division have no key for an AI agent. This competition cannot detect an AI tool that runs on somebody's own computer.",
    rule_pair:
      "Both people and the AI agent may operate. People may instruct and approve the AI during the event.",
    rule_ai:
      "Before the start, people may send the AI agent one instruction. After the start only the AI agent operates. Further instructions, approvals and manual work are not possible.",
    actor_label: "Signed in with",
    actor_human: "The key for people (team login key)",
    actor_agent: "The AI agent's key",
    model_label: "AI model (set by the organizer)",
    budget_label: "Budget (set by the organizer)",
    conditions_note:
      "The model and the budget are an agreement shared by every team. This competition cannot verify the model or the amount actually used.",
    read_only_header: "In this division people only watch",
    read_only_body:
      "The team's AI agent operates. You cannot open the environment or register an endpoint from this screen.",
    agent_read_only_header: "You can only read for now",
    agent_read_only_body: "The AI agent may operate only while the event is being played.",
    instruction_header: "Instruction for the AI agent",
    instruction_hint:
      "You can send it once, before the start. You cannot change or withdraw it afterwards. The AI agent can read it after the start.",
    instruction_label: "Instruction",
    instruction_count: "{count} / {max} characters",
    instruction_send: "Review and send",
    instruction_confirm_header: "Send this instruction?",
    instruction_confirm_body:
      "You can send only once. After that you cannot change it, withdraw it or add another instruction.",
    instruction_confirm_send: "Send",
    instruction_cancel: "Go back and edit",
    instruction_sent_at: "Sent: {time}",
    instruction_hidden: "Sent. The AI agent can read the text after the start.",
    instruction_none: "No instruction has been sent.",
    instruction_missed: "No instruction was sent. It cannot be sent after the start.",
    instruction_error_closed: "The event has started, so the instruction cannot be sent.",
    instruction_error_sent: "This team already sent its instruction.",
    instruction_error_invalid:
      "The text is too long or contains characters that cannot be used. Check the instruction.",
    recovery_header: "Recovery verdict",
    recovery_description:
      "The competition checks every service once a minute. When the last {required} minutes in a row are healthy, the verdict is “Recovered”. It is separate from the score.",
    recovery_minutes: "Healthy in a row: {healthy} / {required} minutes",
    verdict_recovered: "Recovered",
    verdict_unstable: "Unstable",
    verdict_down: "Down",
    verdict_insufficient: "Not enough observations",
    verdict_violation: "Cannot judge",
    detail_recovered: "Every service kept answering for the required time.",
    detail_unstable:
      "The services answer now, but one of them stopped or the environment was rebuilt on the way.",
    detail_down: "At least one service did not answer in the last minute.",
    detail_insufficient:
      "The minutes needed for a verdict have not all been observed. Observation starts once every endpoint is registered and every service has answered once.",
    detail_violation:
      "There is a record of a server outside the team's own environment. Tell the organizer.",
    scoreboard_header: "{name}: ranking ({count} teams)",
    scoreboard_note:
      "Each division has its own ranking. Ranks in different divisions cannot be compared.",
    endpoint_description:
      "Register the URL of the server prepared for your team. A different server is refused. Use an absolute https:// or http:// URL.",
    timeline_label: "Division shown",
    timeline_description: "Showing {count} teams of {name}",
  },
};
