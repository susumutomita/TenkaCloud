// Everything the advanced exercise shows around the real terminal and console:
// the chosen mode, the opening notice, guidance, the recovery result, the case
// memo and the debrief. It reads what the runtime observed and changes nothing in it.
import { say } from "./language.js";
import { practiceClaims, practiceTimeline } from "./practice-debrief.js";
import { hintStage, lastHintStage, playerIsBusy, reachedHintStage } from "./practice-hints.js";
import { claimLabels, mountCaseMemo } from "./practice-memo.js";
import { recoveryReport } from "./practice-recovery.js";

const factsByActivity = {
  "logs-read": "logsRead",
  "trail-read": "trailRead",
  cooled: "cooled",
};
const containmentSteps = new Set(["storage-saved", "key-saved"]);
const awsGuide = {
  ja: "https://aws.amazon.com/jp/blogs/news/what-to-do-when-you-suspect-a-security-event-in-your-aws-account/",
  en: "https://aws.amazon.com/blogs/security/what-to-do-when-you-suspect-a-security-event-in-your-aws-account/",
};

export function mountPracticePlay(document, { language, elapsed, session }) {
  const q = (id) => document.getElementById(id);
  const text = (ja, en) => say(ja, en, language);
  const make = (name, properties = {}, ...children) => {
    const node = Object.assign(document.createElement(name), properties);
    node.append(...children);
    return node;
  };
  const notice = q("hackAlert");
  const dialog = q("practiceHint");
  const desk = q("practiceDesk");
  const reopen = q("openPracticeHint");
  const deeper = q("practiceHintDeeper");
  let hints = false;
  let running = false;
  let round = 0;
  let facts = {};
  let offered = new Set();
  let stage = 0;
  let checked = null;

  const memo = mountCaseMemo(document, desk, {
    language,
    elapsed,
    readEvidence: () => session().readEvidence(),
  });
  reopen.textContent = text("ヒントを見る", "Show hint");
  q("practiceHintClose").textContent = text("閉じて続ける", "Close and continue");
  q("practiceHintBack").textContent = text("前の段階", "Previous stage");
  q("practiceHintNext").textContent = text("次の段階", "Next stage");
  deeper.textContent = text("もう一段くわしく", "Tell me more");

  function guideRows(guide) {
    return [
      [text("確認すること", "What to check"), guide.check],
      [text("見る場所", "Where to look"), guide.where],
      [text("照合すること", "What to compare"), guide.compare],
    ].flatMap(([name, value]) => [make("dt", {}, name), make("dd", {}, value)]);
  }
  function showStage(next) {
    stage = next;
    offered.add(stage);
    const guide = hintStage(stage, language);
    q("practiceHintStage").textContent = text(
      `調査の段階 ${stage + 1}/${lastHintStage + 1}`,
      `Stage ${stage + 1} of ${lastHintStage + 1}`,
    );
    q("practiceHintTitle").textContent = guide.title;
    q("practiceHintRows").replaceChildren(...guideRows(guide));
    q("practiceHintDeeperText").textContent = guide.deeper;
    q("practiceHintDeeperText").hidden = true;
    deeper.setAttribute("aria-expanded", "false");
    q("practiceHintBack").disabled = stage === 0;
    q("practiceHintNext").disabled = stage === lastHintStage;
  }
  function openHint(next) {
    showStage(next);
    if (!dialog.open) dialog.showModal();
  }
  deeper.addEventListener("click", () => {
    const hidden = !q("practiceHintDeeperText").hidden;
    q("practiceHintDeeperText").hidden = hidden;
    deeper.setAttribute("aria-expanded", String(!hidden));
  });
  q("practiceHintBack").addEventListener("click", () => showStage(stage - 1));
  q("practiceHintNext").addEventListener("click", () => showStage(stage + 1));
  // Reopening starts at the furthest stage the player has reached or opened.
  reopen.addEventListener("click", () => openHint(Math.max(reachedHintStage(facts), ...offered)));

  function openNotice(temperature) {
    notice.dataset.kind = "practice";
    q("hackAlertTitle").textContent = text(
      "冷蔵庫の設定が勝手に変わった",
      "The refrigerator setting changed by itself",
    );
    q("hackAlertDetail").textContent = text(
      `設定温度が4℃から70℃に変わった。庫内の実測は${temperature}℃で、上がり続けている。厨房への温度通知も止まっている。`,
      `The setting went from 4°C to 70°C. It is ${temperature}°C inside and rising. The kitchen no longer receives temperature notices.`,
    );
    q("hackAlertRoute").textContent = text(
      "管理アプリ → AWS → 冷蔵庫（設定 4℃ → 70℃）",
      "Management app → AWS → Fridge (setting 4°C → 70°C)",
    );
    q("hackAlertGuide").hidden = !hints;
    if (hints) {
      const guide = hintStage(0, language);
      offered.add(0);
      q("hackAlertGuide").replaceChildren(
        make("h3", {}, guide.title),
        make("dl", { className: "practice-guide-rows" }, ...guideRows(guide)),
      );
    }
    q("ackHackAlert").textContent = text("調査を始める", "Start investigating");
    if (!notice.open) notice.showModal();
  }

  // Saving something is not containment. The last guidance waits for the saved
  // state itself, so closing the wrong key never looks like progress.
  async function checkContainment() {
    const started = round;
    try {
      const { publicAccessBlock, accessKeys, reportedKeyId } = await session().readEvidence();
      const closed = publicAccessBlock !== null && Object.values(publicAccessBlock).every(Boolean);
      const stopped = accessKeys?.some(
        ({ id, status }) => id === reportedKeyId && status === "Inactive",
      );
      if (round === started && closed && stopped) facts.contained = true;
    } catch (error) {
      console.warn("Could not read the containment state for the next hint", error);
    }
  }

  function clearReport() {
    q("practiceRecoveryRows").replaceChildren();
    q("practiceRecoveryRows").hidden = true;
  }
  function showReport(report) {
    const states = {
      done: text("完了", "Done"),
      open: text("未完了", "Not done"),
      unknown: text("未確認", "Not verified"),
    };
    q("practiceRecoveryRows").hidden = report.groups.length === 0;
    if (!report.groups.length) return;
    q("practiceRecoveryRows").replaceChildren(
      make("p", {}, text(`確認した時点：経過 ${elapsed()}`, `Checked at ${elapsed()}`)),
      ...report.groups.map(({ title, rows }) =>
        make(
          "section",
          {},
          make("h3", {}, title),
          make(
            "ul",
            {},
            ...rows.map((row) => {
              const item = make(
                "li",
                {},
                make("strong", {}, row.label),
                make("span", { className: "recovery-state" }, states[row.state]),
                make("span", {}, row.text),
              );
              item.dataset.state = row.state;
              return item;
            }),
          ),
        ),
      ),
    );
  }

  function timelineView(evidence) {
    const rows = practiceTimeline(evidence, checked, language);
    if (!rows)
      return make(
        "p",
        {},
        text(
          "ログかイベント履歴を読み取れなかったため、時系列を作れなかった。何も起きていないという意味ではない。",
          "The logs or the event history could not be read, so there is no timeline. That does not mean nothing happened.",
        ),
      );
    return make(
      "ol",
      { className: "investigation-timeline" },
      ...rows.map((row) =>
        make(
          "li",
          {},
          make(
            "time",
            { dateTime: new Date(row.at).toISOString() },
            `${new Date(row.at).toISOString().slice(11, 19)} UTC`,
          ),
          ` ${row.label}`,
          make("br"),
          row.text,
        ),
      ),
    );
  }
  function claimView(claim) {
    const labels = claimLabels(language);
    const item = make(
      "li",
      {},
      make("strong", {}, claim.label),
      make(
        "span",
        { className: "recovery-state" },
        labels[claim.confirmed ? "confirmed" : "unconfirmed"],
      ),
      make("span", {}, claim.text),
      make(
        "small",
        {},
        text(`メモでの判断：${labels[claim.memo]}`, `In your memo: ${labels[claim.memo]}`),
      ),
    );
    item.dataset.state = claim.confirmed ? "done" : "unknown";
    if (!claim.confirmed && claim.memo === "confirmed")
      item.append(
        make(
          "p",
          { className: "claim-warning" },
          text(
            "メモでは「確定」にしていたが、裏付ける記録は無い。",
            "Your memo called this confirmed, but no record supports it.",
          ),
        ),
      );
    return item;
  }
  function showDebrief(evidence) {
    q("practiceDebrief").replaceChildren(
      make("h3", {}, text("何が起き、どう直したか", "What happened and how it was fixed")),
      timelineView(evidence),
      make("h4", {}, text("記録から言えること", "What the records can show")),
      make(
        "ul",
        { className: "practice-claims" },
        ...practiceClaims(evidence, memo.claims(), language).map(claimView),
      ),
      make(
        "p",
        { className: "debrief-takeaway" },
        text(
          "S3の公開を止めても、すでに漏れたキーは止まらない。キーの無効化は別に必要。",
          "Closing S3 does not stop a key that has already leaked. The key must be deactivated separately.",
        ),
      ),
      make(
        "p",
        {},
        text(
          "実際の業務では、疑いの段階で早めにAWSサポートへケースを開く。",
          "In real work, open an AWS Support case early, as soon as you suspect an incident.",
        ),
        " ",
        make(
          "a",
          { href: awsGuide[language] },
          text(
            "AWS公式：セキュリティイベントが疑われる場合の対応",
            "AWS: What to do when you suspect a security event",
          ),
        ),
      ),
    );
  }

  return {
    get hints() {
      return hints;
    },
    get awsSeen() {
      return facts.trailRead === true;
    },
    begin(withHints, temperature) {
      hints = withHints;
      running = true;
      desk.hidden = false;
      reopen.hidden = !hints;
      openNotice(temperature);
    },
    reset() {
      round += 1;
      running = false;
      facts = {};
      offered = new Set();
      checked = null;
      stage = 0;
      for (const open of [notice, dialog]) if (open.open) open.close();
      desk.hidden = true;
      reopen.hidden = true;
      memo.reset();
      clearReport();
      q("practiceDebrief").replaceChildren();
      q("practiceDebrief").hidden = true;
    },
    paused: () => notice.open || dialog.open,
    observe(activity) {
      if (factsByActivity[activity]) facts[factsByActivity[activity]] = true;
      if (hints && containmentSteps.has(activity)) checkContainment();
    },
    /** Open the guidance for a newly reached stage once, when it interrupts nothing. */
    offerHint() {
      const reached = reachedHintStage(facts);
      if (!running || !hints || offered.has(reached) || playerIsBusy(document)) return;
      for (let passed = 0; passed < reached; passed++) offered.add(passed);
      openHint(reached);
    },
    report(evidence) {
      const { progress, revision } = evidence;
      checked = { revision, app: progress.app };
      if (progress.storage && progress.permissions) facts.contained = true;
      const report = recoveryReport(evidence, hints, language);
      showReport(report);
      return report.title;
    },
    unjudged() {
      clearReport();
      return text(
        "読み取りに失敗し、復旧したか判定できませんでした。もう一度確認してください。",
        "The reading failed, so recovery could not be judged. Check again.",
      );
    },
    async finish() {
      running = false;
      const started = round;
      if (dialog.open) dialog.close();
      reopen.hidden = true;
      q("practiceDebrief").hidden = false;
      q("practiceDebrief").replaceChildren(
        make("p", {}, text("記録を読み取っています…", "Reading the records…")),
      );
      let evidence = null;
      try {
        evidence = await session().readEvidence();
      } catch (error) {
        console.warn("Could not read the records for the debrief", error);
      }
      if (round === started) showDebrief(evidence);
    },
  };
}
