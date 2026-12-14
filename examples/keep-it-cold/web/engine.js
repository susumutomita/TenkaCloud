import { foodHot, freshFood, menuFor, PORTIONS } from "./menu.js";

const LEGACY_LIMIT = 75;
export const LIMIT = 100;
export const COLD = 8;
export const TICK_MS = 1800;
export const UNSAFE_SETPOINT = 70;
const LEGACY_DELIVERY_TICKS = Object.freeze([16, 29, 42, 55, 68]);
const BROWSER_DELIVERY_TICKS = Object.freeze([25, 42, 59, 76, 93]);
export const deliveriesFor = ({ twoRounds } = {}) =>
  twoRounds ? BROWSER_DELIVERY_TICKS : LEGACY_DELIVERY_TICKS;
const clock = (t) => {
  const sec = Math.floor((t * TICK_MS) / 1000);
  return `${String(Math.floor(sec / 60)).padStart(2, "0")}:${String(sec % 60).padStart(2, "0")}`;
};
const note = (s, title, kind = "info") => s.log.unshift({ time: s.t, title, kind });
const incident = (s, title, kind = "info") => {
  s.incident = { title, kind };
  note(s, title, kind);
};
const recordSetpoint = (s, to, by) => {
  if (s.target === to) return;
  s.setpoints.push({ t: s.t, from: s.target, to, by });
  s.target = to;
};
export const fresh = () => ({
  phase: "idle",
  t: 0,
  temp: 4.7,
  freezer: -18,
  food: freshFood(),
  target: 4,
  appTarget: 4,
  mode: "open",
  appPolicy: "legacy",
  opsPolicy: "exception",
  automation: false,
  verified: false,
  sample: { temp: 4.7, t: 0 },
  awaitingSample: false,
  checkpoints: [],
  setpoints: [],
  stock: 24,
  served: 0,
  lost: 0,
  missed: 0,
  orderBlock: null,
  score: 100,
  stable: 0,
  trace: [],
  log: [],
  incident: {
    title: "ランチ前、冷蔵庫の温度が上がり始めた。食材を守り、営業を続けよう。",
    kind: "info",
  },
});
const penalize = (s, points) => {
  s.score = Math.max(0, s.score - points);
};
export const eventId = (t) => `EVT-${String(t).padStart(2, "0")}`;
export function latestWrite(s) {
  const x =
    s.checkpoints.at(-1) ??
    (s.phase === "idle" ? null : { stage: "ingress", blocked: false, t: 0 });
  if (!x) return null;
  const maintenanceSource = s.twoRounds ? "Lambdaの再更新" : "運用ジョブ";
  const refusal = x.boundary === "cloud" ? "AWSで拒否" : "冷蔵庫で拒否";
  return {
    ...x,
    id: eventId(x.t),
    time: clock(x.t),
    source: x.stage === "automation" ? maintenanceSource : "管理アプリ",
    command: "温度設定 70℃",
    outcome: x.blocked ? refusal : "冷蔵庫に反映",
  };
}
function inspectApp(s) {
  return [
    "開店準備｜厨房担当｜4℃に設定",
    ...(s.twoRounds && s.phase !== "idle"
      ? [
          "EVT-00 00:00｜管理アプリ｜在庫検索 → app/query.js",
          "EVT-00 00:00｜データベース｜SQLインジェクションを検知（入力は非表示）｜在庫検索なのに設定を更新：4℃ → 70℃",
        ]
      : []),
    ...(s.phase === "idle" ? [] : ["EVT-00 00:00｜閲覧担当｜70℃の指示｜本体に反映"]),

    ...s.checkpoints
      .filter((x) => x.stage === "ingress")
      .map(
        (x) =>
          `${eventId(x.t)} ${clock(x.t)}｜閲覧担当｜70℃の指示｜${x.blocked ? "本体への反映を拒否" : "本体に反映"}`,
      ),
    s.appPolicy === "restricted"
      ? "現在：厨房担当だけが設定を変更できる。"
      : "現在：温度を見るだけの担当者にも設定変更を許している。",
  ];
}
function inspectRoundTwo(s) {
  return [
    "演習証跡｜S3の公開ブロックを確認。運用ロールに期限切れの一時ポリシーが残っている。",
    ...s.checkpoints
      .filter((x) => x.stage === "automation")
      .map(
        (x) =>
          `${eventId(x.t)} ${clock(x.t)}｜Lambdaの再更新｜運用ロール｜${x.blocked ? "AWSで拒否" : "承認した版と異なるLambdaが冷蔵庫を70℃に変更"}`,
      ),
    `現在｜S3公開ブロック ${s.bucketPrivate ? "設定済み" : "未完了"}／一時ポリシー ${s.opsPolicy === "scoped" ? "解除済み" : "残存"}／Lambda ${s.lambdaDrift ? "書き換わった版" : "想定した版"}`,
  ];
}
function inspectOperations(s) {
  return [
    "昨日｜障害対応のため、自動設定が届く冷蔵庫を一時的に拡大",
    "解除期限｜今朝まで｜担当：運用当番｜引き継ぎ記録なし",
    ...s.checkpoints
      .filter((x) => x.stage === "automation")
      .map(
        (x) =>
          `${eventId(x.t)} ${clock(x.t)}｜運用の自動設定｜70℃の指示｜${x.blocked ? "本体への反映を拒否" : "本体に反映"}`,
      ),
    s.opsPolicy === "scoped"
      ? "現在：運用チームの一時的な許可は解除済み。"
      : "現在：この冷蔵庫への一時的な許可が残っている。",
  ];
}
export function inspect(s, kind) {
  if (kind === "app") return inspectApp(s);
  if (kind === "ops") return s.twoRounds ? inspectRoundTwo(s) : inspectOperations(s);
  return [];
}
function invalidate(s) {
  s.verified = false;
  s.stable = 0;
}
function completeRecovery(s) {
  s.appTarget = 4;
  s.verified = true;
  if (!s.twoRounds) {
    incident(
      s,
      "厨房担当の指示は通った。閲覧担当と特別な自動設定は通らない。冷却を見守る。",
      "good",
    );
    return;
  }
  if (s.stock >= PORTIONS) {
    s.phase = "win";
    incident(s, "冷却と監視が復旧。営業を守った。", "good");
  } else {
    s.phase = "fail";
    incident(s, "冷却は復旧したが、食材が足りない。", "bad");
  }
}
const actions = Object.freeze({
  verified(s) {
    if (s.mode !== "open") return;
    s.mode = "verified";
    invalidate(s);
    incident(s, "本体で設定するモードに切り替えた。厨房には温度が届くが、設定はまだ変えていない。");
  },
  offline(s) {
    if (s.mode === "offline") return;
    s.mode = "offline";
    s.awaitingSample = true;
    invalidate(s);
    incident(s, "厨房「こっちでは温度が見えない。現地で確認できる？」", "bad");
  },
  reconnect(s) {
    if (s.mode !== "offline") return;
    s.mode = "verified";
    s.awaitingSample = true;
    invalidate(s);
    incident(s, "監視回線を再接続。設定は現地のまま。厨房は新しい測定値を待っています。");
  },
  open(s) {
    if (s.mode !== "verified") return;
    s.mode = "open";
    invalidate(s);
    incident(s, "遠隔操作を再開。切断中に届いた古い指示は本体に反映しない。");
  },
  "app-fix"(s) {
    if (s.appPolicy === "restricted") return;
    s.appPolicy = "restricted";
    invalidate(s);
    incident(
      s,
      s.twoRounds
        ? "アプリを更新。最初の書き換え経路を閉じました。現在の設定は本体で確認してください。"
        : "設定を変更できるのは厨房担当だけになった。運用の自動設定には影響しない。",
      "good",
    );
  },
  "ops-fix"(s) {
    if (s.opsPolicy === "scoped") return;
    s.opsPolicy = "scoped";
    s.automation = false;
    invalidate(s);
    incident(
      s,
      s.twoRounds
        ? "IAMの一時ポリシーを解除した。Lambdaの実行版は別途確認が必要。"
        : "期限を過ぎた運用チームの許可を解除した。厨房からの監視は止めていない。",
      "good",
    );
  },
  cool(s) {
    s.appTarget = 4;
    invalidate(s);
    if (s.mode === "open") {
      recordSetpoint(s, 4, "cloud");
      incident(s, "クラウドからの4℃の指示を本体が反映した。庫内はこれから冷える。", "good");
    } else
      incident(
        s,
        "クラウドの指示は4℃。今は本体で操作するモードなので、冷蔵庫の設定は変わっていない。",
        "bad",
      );
  },
  "local-cool"(s) {
    if (s.target === 4) return;
    recordSetpoint(s, 4, "you");
    invalidate(s);
    incident(s, "本体で4℃に戻した。冷却を始めた。", "good");
  },
  check(s) {
    invalidate(s);
    if (s.mode !== "open" || s.awaitingSample)
      incident(
        s,
        "まだ確認できない。厨房に新しい温度が届き、通常の遠隔操作ができる状態に戻す。",
        "bad",
      );
    else if (s.appPolicy !== "restricted" || s.opsPolicy !== "scoped")
      incident(s, "閲覧担当か運用の自動設定に、まだ不要な変更権限が残っている。", "bad");
    else if (s.target !== 4)
      incident(s, "書き換え元は止めました。本体の設定を4℃に戻してから確認してください。", "bad");
    else completeRecovery(s);
  },
});
function dueStage(s) {
  if (!s.twoRounds) {
    if (s.t % 9 !== 0) return null;
    return s.t % 18 === 9 ? "ingress" : "automation";
  }
  if (s.opsDue !== null && s.t >= s.opsDue && (s.t - s.opsDue) % 9 === 0) return "automation";
  if (s.appPolicy === "legacy" && s.t % 9 === 0) return "ingress";
  return null;
}
function blockedOrderReason(s) {
  if (s.stock < PORTIONS) return "食材が足りず、料理を出せません。";
  if (s.mode === "offline" || s.awaitingSample) return "厨房で温度を確認できず、料理を出せません。";
  return "庫内温度が高く、仕込んだ料理を出せません。";
}
function applyIncident(s, stage) {
  const accepted = stage === "ingress" ? s.appPolicy === "legacy" : s.opsPolicy === "exception";
  if (stage === "automation") s.automation = accepted;
  const applies = accepted && s.mode === "open";
  const deviceBoundary = applies ? undefined : "device";
  s.checkpoints.push({
    stage,
    blocked: !applies,
    t: s.t,
    boundary: accepted ? deviceBoundary : "cloud",
  });
  const origin = stage === "ingress" ? "閲覧担当" : "運用の自動設定";
  if (accepted) s.appTarget = UNSAFE_SETPOINT;
  if (applies) {
    recordSetpoint(s, UNSAFE_SETPOINT, "unknown");
    invalidate(s);
    incident(
      s,
      s.twoRounds && stage === "automation"
        ? "また70℃に変わった。今回は管理アプリを通っていません。AWS側の変更履歴を確認してください。"
        : `${origin}の指示で、本体の設定が再び70℃に変わった。`,
      "bad",
    );
  } else if (accepted) {
    incident(s, `${origin}から70℃の指示。本体には反映されなかった。`, "good");
  } else note(s, `${origin}の設定変更を拒否した。`, "good");
}
function updateTemperature(s) {
  const cooling = s.target === 4;
  // The setpoint can stop cooling, but cannot heat the appliance to 70°C.
  s.temp += ((cooling ? 4 : 33) - s.temp) * (cooling ? 0.16 : 0.09);
  s.freezer += ((cooling ? -18 : 33) - s.freezer) * (cooling ? 0.17 : 0.055);
  s.trace.push(s.temp);
  if (!s.practice && s.mode !== "offline") {
    s.sample = { temp: s.temp, t: s.t };
    if (s.awaitingSample) incident(s, "厨房「温度、こっちでも確認できた」", "good");
    s.awaitingSample = false;
  }
}
function ageStock(s) {
  for (const item of menuFor(s)) {
    const batch = s.food[item.id];
    batch.stress = foodHot(s, item) ? batch.stress + 1 : 0;
    if (batch.stress >= item.ticks && batch.stock >= PORTIONS && s.stock >= PORTIONS) {
      batch.stress = 0;
      batch.stock -= PORTIONS;
      batch.lost += PORTIONS;
      s.stock -= PORTIONS;
      s.lost += PORTIONS;
      penalize(s, 10);
      note(s, `${item.name}：${item.damage}。3食分の損失。`, "bad");
    }
  }
}
function serveOrder(s) {
  const ready = menuFor(s).filter((item) => !foodHot(s, item) && s.food[item.id].stock >= PORTIONS);
  if (ready.length && s.mode !== "offline" && !s.awaitingSample && s.stock >= PORTIONS) {
    const item = ready.find((x) => x.id === "tuna") ?? ready[0];
    const batch = s.food[item.id];
    batch.stock -= PORTIONS;
    batch.served += PORTIONS;
    s.stock -= PORTIONS;
    s.served += PORTIONS;
    s.orderBlock = null;
    note(s, `${item.name}を使った料理を3食提供。`, "good");
  } else {
    s.missed += PORTIONS;
    s.orderBlock = blockedOrderReason(s);
    penalize(s, 15);
    note(s, "注文3食を取り消し。−15点", "bad");
  }
}
function assessOutcome(s) {
  s.stable =
    s.verified &&
    s.mode === "open" &&
    !s.awaitingSample &&
    s.target === 4 &&
    s.temp <= COLD &&
    s.freezer <= -12
      ? s.stable + 1
      : 0;
  if (s.t >= 18 && s.stable >= 5 && s.stock >= 3) {
    s.phase = "win";
    incident(s, "冷却・監視・正規の遠隔操作を確認。営業を続けられる。", "good");
  } else if (s.t >= (s.twoRounds ? LIMIT : LEGACY_LIMIT)) {
    s.phase = "fail";
    incident(s, "時間切れ。復旧できたものと、間に合わなかったものを確認しよう。", "bad");
  }
}
function tick(s) {
  s.t++;
  if (s.twoRounds && s.opsDue === null && s.appPolicy === "restricted" && s.target === 4)
    s.opsDue = s.t + 6;
  const stage = s.practice ? null : dueStage(s);
  if (stage) applyIncident(s, stage);
  updateTemperature(s);
  ageStock(s);
  if (deliveriesFor(s).includes(s.t)) serveOrder(s);
  if (s.practice) {
    if (s.t >= LIMIT) {
      s.phase = "fail";
      incident(s, "時間切れ。復旧できたものを確認しよう。", "bad");
    }
  } else assessOutcome(s);
}
export function advance(previous, command) {
  if (command === "start") {
    const s = {
      ...fresh(),
      phase: "running",
      target: UNSAFE_SETPOINT,
      appTarget: UNSAFE_SETPOINT,
      setpoints: [{ t: 0, from: 4, to: UNSAFE_SETPOINT, by: "unknown" }],
      trace: [4.7],
    };
    incident(
      s,
      "厨房「冷却が止まった。設定が70℃？ 大間のマグロとアイス、開店までに守れる？」",
      "bad",
    );
    return s;
  }
  if (command === "reset") return fresh();
  if (previous.phase !== "running") return previous;
  const s = {
    ...previous,
    trace: [...previous.trace],
    log: [...previous.log],
    checkpoints: [...previous.checkpoints],
    setpoints: [...previous.setpoints],
    food: Object.fromEntries(Object.entries(previous.food).map(([id, row]) => [id, { ...row }])),
  };
  if (command === "tick") tick(s);
  else if (Object.hasOwn(actions, command)) actions[command](s);
  return s;
}
