// The player's own case notes. They stay in this page's memory: they are not
// stored, sent or scored, and nothing in the exercise waits for them.
import { say } from "./language.js";

const maxSnapshots = 3;
const fields = [
  [
    "time",
    "時刻",
    "Time",
    "例：最後に正常だった時刻と、最初の異常",
    "e.g. last normal time and first anomaly",
  ],
  ["target", "対象", "Target", "例：何が変わったか", "e.g. what changed"],
  ["impact", "影響", "Impact", "例：厨房で何が止まったか", "e.g. what stopped in the kitchen"],
];
const claims = [
  [
    "bucketExposed",
    "バケットの公開を防ぐ設定が外れていた",
    "The bucket's public access protection was off",
  ],
  ["keyUsed", "漏えいしたキーが使われた", "The exposed key was used"],
  ["objectRead", "報告ファイルが外部から読まれた", "Someone outside read the report file"],
];

export function claimLabels(language) {
  return {
    unconfirmed: say("未確認", "Not confirmed", language),
    suspected: say("疑い", "Suspected", language),
    confirmed: say("確定", "Confirmed", language),
  };
}

// The key ID is only a note on file. A copy needs something that was read live.
const readAnything = ({ revision, setpoint, publicAccessBlock, accessKeys, app, changes, trail }) =>
  [revision, setpoint, publicAccessBlock, accessKeys, app, changes, trail].some(
    (part) => part !== null,
  );

export function mountCaseMemo(document, root, { language, readEvidence, elapsed }) {
  const text = (ja, en) => say(ja, en, language);
  const make = (name, properties = {}, ...children) => {
    const node = Object.assign(document.createElement(name), properties);
    node.append(...children);
    return node;
  };
  const labels = claimLabels(language);
  const inputs = Object.fromEntries(
    fields.map(([id, , , ja, en]) => [
      id,
      make("input", {
        type: "text",
        maxLength: 200,
        autocomplete: "off",
        placeholder: text(ja, en),
      }),
    ]),
  );
  const evidence = make("textarea", { rows: 3, maxLength: 1000 });
  const choices = Object.fromEntries(
    claims.map(([id]) => [
      id,
      make(
        "select",
        {},
        ...Object.entries(labels).map(([value, label]) => make("option", { value }, label)),
      ),
    ]),
  );
  const save = make("button", { type: "button", id: "saveEvidence" });
  const status = make("p", { className: "case-memo-status" });
  status.setAttribute("role", "status");
  const snapshots = make("div", { className: "case-snapshots" });
  const labelled = (label, control) => make("label", {}, make("span", {}, label), control);
  const memo = make(
    "details",
    { id: "caseMemo", className: "case-memo" },
    make("summary", {}, text("ケースメモ", "Case memo")),
    make(
      "p",
      { className: "case-memo-note" },
      text(
        "書いた内容はこの画面にだけ残る。外部へは送らず、得点にも使わない。",
        "Your notes stay on this page only. They are not sent anywhere and do not affect the score.",
      ),
    ),
    make(
      "div",
      { className: "case-memo-fields" },
      ...fields.map(([id, ja, en]) => labelled(text(ja, en), inputs[id])),
    ),
    labelled(text("見た証跡", "Evidence you looked at"), evidence),
    make(
      "fieldset",
      {},
      make("legend", {}, text("それぞれ、どこまで言えるか", "How sure you are of each claim")),
      ...claims.map(([id, ja, en]) => labelled(text(ja, en), choices[id])),
    ),
    make(
      "p",
      { className: "case-memo-note" },
      text(
        "関数のリビジョン、S3とIAMの設定、ログを読み取って、いまの状態の控えを残せる。設定は変わらない。",
        "You can keep a copy of the current function revision, S3 and IAM settings, and logs. It changes nothing.",
      ),
    ),
    save,
    status,
    snapshots,
  );
  root.append(memo);
  let count = 0;
  let round = 0;

  function saveLabel() {
    save.textContent = text(
      `いまの状態の控えを残す（${count}/${maxSnapshots}）`,
      `Keep a copy of the current state (${count}/${maxSnapshots})`,
    );
    save.disabled = count >= maxSnapshots;
  }
  function reset() {
    round += 1;
    count = 0;
    memo.open = false;
    for (const input of [...Object.values(inputs), evidence]) input.value = "";
    for (const choice of Object.values(choices)) choice.value = "unconfirmed";
    status.textContent = "";
    snapshots.replaceChildren();
    saveLabel();
  }
  save.addEventListener("click", async () => {
    const started = round;
    const when = elapsed();
    save.disabled = true;
    status.textContent = text("読み取っています…", "Reading…");
    let copy = null;
    try {
      copy = await readEvidence();
    } catch (error) {
      console.warn("Could not read the evidence snapshot", error);
    }
    if (round !== started) return;
    if (copy && readAnything(copy)) {
      count += 1;
      snapshots.append(snapshotView(make, text, copy, count, when));
      status.textContent = text(`控え${count}を残した。`, `Copy ${count} saved.`);
    } else {
      status.textContent = text(
        "読み取れなかったので、控えは残していない。",
        "It could not be read, so no copy was saved.",
      );
    }
    saveLabel();
  });
  reset();
  return {
    reset,
    claims: () =>
      Object.fromEntries(Object.entries(choices).map(([id, choice]) => [id, choice.value])),
  };
}

function snapshotView(make, text, copy, number, when) {
  const unread = text("読み取れなかった", "Could not be read");
  const records = (page, line) => {
    if (!page) return unread;
    const rows = page.Events?.toReversed() ?? page.events;
    return make(
      "details",
      {},
      make("summary", {}, text(`${rows.length}件の記録`, `${rows.length} records`)),
      make("pre", {}, rows.map(line).join("\n")),
    );
  };
  const logLine = ({ timestamp, message }) => `${new Date(timestamp).toISOString()} ${message}`;
  const block = copy.publicAccessBlock;
  const items = [
    [text("関数のリビジョン", "Function revision"), copy.revision ?? unread],
    [
      text("冷蔵庫の設定温度と運用モード", "Refrigerator setting and operating mode"),
      copy.setpoint === null ? unread : `${copy.setpoint}℃ / ${copy.mode}`,
    ],
    [
      text("S3の公開ブロック設定", "S3 Block Public Access settings"),
      block
        ? Object.entries(block)
            .map(([name, on]) => `${name}: ${on}`)
            .join("\n")
        : unread,
    ],
    [
      text("IAMのアクセスキー", "IAM access keys"),
      copy.accessKeys?.map(({ id, status }) => `${id}: ${status}`).join("\n") ?? unread,
    ],
    ["app.log", records(copy.app, logLine)],
    ["aws-changes.log", records(copy.changes, logLine)],
    [
      text("管理イベント（CloudTrail）", "Management events (CloudTrail)"),
      records(copy.trail, (event) => event.CloudTrailEvent),
    ],
  ];
  return make(
    "details",
    { className: "case-snapshot" },
    make("summary", {}, text(`控え${number}（経過 ${when}）`, `Copy ${number} (at ${when})`)),
    make(
      "dl",
      {},
      ...items.flatMap(([name, value]) => [make("dt", {}, name), make("dd", {}, value)]),
    ),
  );
}
