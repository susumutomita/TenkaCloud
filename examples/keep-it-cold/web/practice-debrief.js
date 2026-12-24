// Build the closing timeline from the recorded trail and the state read at the
// end. Missing data stays "not verified"; nothing here is assumed from a click.
import { say } from "./language.js";

// The 32-bit edition names one identity for the player. The 64-bit edition has
// one for the console and one for the AWS CLI.
const players = new Set(["practice-session", "fridge-participant", "fridge-repair"]);
const setpointName = "/tc-keep-it-cold-defense-browser/setpoint";
const blockFlags = [
  "BlockPublicAcls",
  "IgnorePublicAcls",
  "BlockPublicPolicy",
  "RestrictPublicBuckets",
];

const target = (event) => event.Resources[0]?.ResourceName;
const requestOf = (event) => JSON.parse(event.CloudTrailEvent).requestParameters ?? {};
const at = (event) => event.EventTime * 1000;
// A refused call is in the history too, but it changed nothing.
const refused = (event) => JSON.parse(event.CloudTrailEvent).errorCode !== undefined;
const isCodeUpdate = (event) => event.EventName.startsWith("UpdateFunctionCode");
const isStorageUpdate = (event) => /^(Put|Delete)BucketPublicAccessBlock$/.test(event.EventName);
const isSetpoint = (event) => event.EventName === "PutParameter" && target(event) === setpointName;

function openedStorage(event) {
  const block = requestOf(event).PublicAccessBlockConfiguration;
  return (
    event.EventName === "PutBucketPublicAccessBlock" &&
    !players.has(event.Username) &&
    blockFlags.some((flag) => block?.[flag] === false)
  );
}

function causes(events, evidence, text) {
  const label = text("AWS側の原因", "Cause in AWS");
  const usedReportedKey = (event) =>
    evidence.reportedKeyId !== null && event.AccessKeyId === evidence.reportedKeyId;
  return [
    ...events.filter(openedStorage).map((event) => ({
      at: at(event),
      label,
      text: text(
        "S3バケットの公開を防ぐ設定の一部が外された。",
        "Part of the S3 bucket's public access protection was turned off.",
      ),
    })),
    ...events
      .filter((event) => usedReportedKey(event) && isCodeUpdate(event))
      .map((event) => ({
        at: at(event),
        label,
        text: text(
          "S3に残されていたものと同じキーで、Lambdaのコードが書き換えられた。",
          "The Lambda code was replaced with the same key that was left in S3.",
        ),
      })),
  ];
}

function anomaly(events, evidence, text) {
  const heated = evidence.app.events.find(({ message }) =>
    message.includes("setpoint changed to 70 C"),
  );
  if (!heated) return [];
  const sameKey = events.some(
    (event) =>
      isSetpoint(event) &&
      event.AccessKeyId !== undefined &&
      event.AccessKeyId === evidence.reportedKeyId &&
      event.EventTime === Math.floor(heated.timestamp / 1000),
  );
  return [
    {
      at: heated.timestamp,
      label: text("最初の温度異常", "First temperature anomaly"),
      text: sameKey
        ? text(
            "冷蔵庫の設定が70℃に変わった。イベント履歴にも、同じ時刻に同じキーで変えた記録がある。",
            "The refrigerator setting changed to 70°C. The event history shows a change with the same key at the same time.",
          )
        : text("冷蔵庫の設定が70℃に変わった。", "The refrigerator setting changed to 70°C."),
    },
  ];
}

const unread = (text) =>
  text("終了時の状態は読み取れなかった。", "The final state could not be read.");

function keyResult(event, evidence, text) {
  const reported = evidence.accessKeys?.find(({ id }) => id === evidence.reportedKeyId);
  if (!reported) return unread(text);
  if (requestOf(event).accessKeyId !== evidence.reportedKeyId)
    return text(
      "S3に残されていたキーとは別のキーを変えた。",
      "This is not the key that was left in S3.",
    );
  return reported.status === "Inactive"
    ? text("終了時、漏えいしたキーは無効。", "At the end, the exposed key was inactive.")
    : text("終了時、漏えいしたキーは有効。", "At the end, the exposed key was active.");
}

function codeResult(evidence, checked, text) {
  if (evidence.revision === null) return unread(text);
  if (checked === null || checked.revision !== evidence.revision || checked.app === null)
    return text(
      "終了時の版が正しく動くかは確認していない。",
      "Whether the final version works was not checked.",
    );
  return checked.app
    ? text(
        "終了時の版は、仕様どおりに動くことを確認した。",
        "The final version was checked and works as specified.",
      )
    : text(
        "終了時の版は、仕様どおりに動いていない。",
        "The final version does not work as specified.",
      );
}

function storageResult({ publicAccessBlock }, text) {
  if (publicAccessBlock === null) return unread(text);
  return blockFlags.every((flag) => publicAccessBlock[flag])
    ? text(
        "終了時、公開を止める4項目はすべて有効。",
        "At the end, all four blocking settings were on.",
      )
    : text("終了時、無効の項目が残っていた。", "At the end, at least one setting was still off.");
}

function setpointResult({ setpoint }, text) {
  return setpoint === null
    ? unread(text)
    : text(`終了時の設定は${setpoint}℃。`, `The final setting was ${setpoint}°C.`);
}

function modeResult({ mode }, text) {
  if (mode === null) return unread(text);
  return mode === "kitchen-service"
    ? text("終了時は営業中。", "At the end it was in service.")
    : text("終了時は点検中。", "At the end it was in maintenance.");
}

function changeText(event, evidence, checked, text) {
  if (event.EventName === "UpdateAccessKey")
    return [
      text("IAMのアクセスキーの状態を変えた。", "You changed an IAM access key's status."),
      keyResult(event, evidence, text),
    ];
  if (isCodeUpdate(event))
    return [
      text("Lambdaのコードを反映した。", "You deployed the Lambda code."),
      codeResult(evidence, checked, text),
    ];
  if (isStorageUpdate(event))
    return [
      text("S3の公開設定を保存した。", "You saved the S3 public access settings."),
      storageResult(evidence, text),
    ];
  return isSetpoint(event)
    ? [
        text("冷蔵庫の設定温度を変えた。", "You changed the refrigerator setting."),
        setpointResult(evidence, text),
      ]
    : [text("運用モードを変えた。", "You changed the operating mode."), modeResult(evidence, text)];
}

// A repeated save of the same thing is one row, at the time of the last save.
function actions(events, evidence, checked, text) {
  const last = new Map();
  for (const event of events) {
    if (!players.has(event.Username) || refused(event)) continue;
    const what = isStorageUpdate(event) ? "storage" : event.EventName;
    const change = `${what} ${requestOf(event).accessKeyId ?? target(event)}`;
    last.delete(change);
    last.set(change, event);
  }
  return [...last.values()].map((event) => ({
    at: at(event),
    label: text("行った操作", "Your action"),
    text: changeText(event, evidence, checked, text).join(text("", " ")),
  }));
}

/** Null when the trail or the application log could not be read. */
export function practiceTimeline(evidence, checked, language) {
  if (!evidence?.trail || !evidence.app) return null;
  const text = (ja, en) => say(ja, en, language);
  // The history arrives newest first.
  const events = evidence.trail.Events.toReversed();
  return [
    ...causes(events, evidence, text),
    ...anomaly(events, evidence, text),
    ...actions(events, evidence, checked, text),
  ].toSorted((a, b) => a.at - b.at);
}

/** What the records can and cannot establish, next to what the player wrote down. */
export function practiceClaims(evidence, memo, language) {
  const text = (ja, en) => say(ja, en, language);
  const events = evidence?.trail?.Events ?? null;
  const noHistory = text(
    "イベント履歴を読み取れなかった。",
    "The event history could not be read.",
  );
  const claim = (id, label, confirmed, found, missing) => ({
    id,
    label,
    confirmed,
    text: confirmed ? found : missing,
    memo: memo[id],
  });
  const opened = events?.some(openedStorage) ?? false;
  const keyUsed =
    events?.some((event) => event.AccessKeyId && event.AccessKeyId === evidence.reportedKeyId) ??
    false;
  return [
    claim(
      "bucketExposed",
      text("バケットの公開を防ぐ設定が外れていた", "The bucket's public access protection was off"),
      opened,
      text(
        "設定を外した記録がイベント履歴にある。",
        "The event history records the change that turned it off.",
      ),
      events
        ? text("裏付ける記録が見つからなかった。", "No supporting record was found.")
        : noHistory,
    ),
    claim(
      "keyUsed",
      text("漏えいしたキーが使われた", "The exposed key was used"),
      keyUsed,
      text(
        "S3に残されていたキーのIDと、変更に使われたキーのIDが一致する。",
        "The key ID left in S3 matches the key ID used for the changes.",
      ),
      events
        ? text("裏付ける記録が見つからなかった。", "No supporting record was found.")
        : noHistory,
    ),
    claim(
      "objectRead",
      text("報告ファイルが外部から読まれた", "Someone outside read the report file"),
      false,
      "",
      text(
        "S3のオブジェクトの読み取りはデータイベントで、この演習では記録していない。読まれたとも、読まれていないとも言えない。",
        "Reading an S3 object is a data event, and this exercise does not record data events. The records show neither that it was read nor that it was not.",
      ),
    ),
  ];
}
