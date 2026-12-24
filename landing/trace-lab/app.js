import { ANSWER_FORMS, graphActions, graphMarks } from "./answers.js?v=aac25d202e";
import { COPY, chooseLanguage, fill } from "./copy.js?v=aac25d202e";
import { box, button, element, link, paragraphs, sourceList } from "./dom.js?v=aac25d202e";
import {
  answerOf,
  conceptStatus,
  currentCheckpoint,
  isComplete,
  isStarted,
  PHASES,
  recordOf,
  saveDraft,
  solvedCount,
  statusOf,
  submit,
  takeHint,
} from "./engine.js?v=aac25d202e";
import { EVIDENCE_VIEWS } from "./evidence.js?v=aac25d202e";
import { graphView } from "./graph.js?v=aac25d202e";
import { knowledgeMap } from "./knowledge-map.js?v=aac25d202e";

const PORTRAIT = "(max-width: 720px)";

/** 画面全体。エピソードと知識マップは引数で受け取り、特定の話を前提にしない。 */
export function mountLab({ episodes, concepts, season, store }) {
  const byId = (id) => document.getElementById(id);
  const portrait = window.matchMedia(PORTRAIT);
  let lang = chooseLanguage(location.search, navigator.languages);
  // cursor は "briefing"、チェックポイントの id、"ending" のどれか。
  let place = placeFromUrl();
  let verdict = null;
  let confirmingReset = false;
  let notice = store.problem;
  const tabs = new Map();
  const graphs = new Map();

  function placeFromUrl() {
    const id = new URLSearchParams(location.search).get("episode");
    const episode = episodes.find((entry) => entry.id === id);
    return episode ? { episode, cursor: resumeCursor(episode) } : null;
  }

  function resumeCursor(episode) {
    if (!isStarted(store.progress, episode)) return "briefing";
    return currentCheckpoint(store.progress, episode)?.id ?? "ending";
  }

  function graphUi(viewId) {
    if (!graphs.has(viewId))
      graphs.set(viewId, { selected: null, cursor: null, opened: new Set(), tableOpen: false });
    return graphs.get(viewId);
  }

  /** 読み直したあとも、答えに入れたアドレスまでは開いた状態に戻す。 */
  function openAnswered(checkpoint, answers) {
    for (const phase of PHASES)
      for (const part of checkpoint[phase].parts) {
        if (part.type !== "trail") continue;
        const { opened } = graphUi(part.view);
        for (const hop of answerOf(part, answers[phase])) {
          opened.add(part.start);
          opened.add(hop.node);
        }
      }
  }

  // ---- 部品 ----

  function mapSection(episode, heading) {
    const copy = COPY[lang];
    const section = element("section", undefined, "panel");
    section.append(
      element("h2", heading),
      element("p", copy.mapLead, "quiet"),
      knowledgeMap(concepts, conceptStatus(concepts, episodes, store.progress, episode), {
        copy,
        lang,
      }),
    );
    return section;
  }

  function episodeCard(episode) {
    const copy = COPY[lang];
    const done = solvedCount(store.progress, episode);
    const total = episode.checkpoints.length;
    const label = isComplete(store.progress, episode)
      ? copy.review
      : isStarted(store.progress, episode)
        ? copy.resume
        : copy.start;
    const bar = element("progress");
    bar.max = total;
    bar.value = done;
    bar.setAttribute("aria-label", fill(copy.checkpointsDone, { total, done }));
    const card = element("article", undefined, "episode-card");
    card.append(
      box(
        "episode-text",
        element("p", fill(copy.episodeNumber, { number: episode.number }), "eyebrow"),
        element("h3", episode.title[lang]),
        element("p", episode.summary[lang]),
        bar,
        element("p", fill(copy.checkpointsDone, { total, done }), "quiet"),
      ),
      button(fill(label, { number: episode.number }), () => openEpisode(episode), "primary"),
    );
    return card;
  }

  function caseSection() {
    const copy = COPY[lang];
    const section = element("section", undefined, "panel case");
    section.append(
      element("p", copy.caseHeading, "eyebrow"),
      element("h2", season.title[lang]),
      element("p", fill(copy.caseLead, { checked: season.checked[lang] }), "quiet"),
    );
    const list = element("ol", undefined, "case-facts");
    for (const fact of season.facts) {
      const item = element("li");
      item.append(element("p", fact.text[lang]), sourceList(fact.sources, copy.sources));
      list.append(item);
    }
    section.append(
      list,
      box(
        "unconfirmed",
        element("strong", copy.unconfirmed),
        element("p", season.unconfirmed[lang]),
      ),
    );
    return section;
  }

  function recordSection() {
    const copy = COPY[lang];
    const section = element("section", undefined, "panel record");
    section.append(element("h2", copy.record), element("p", copy.recordNote));
    if (confirmingReset) {
      const yes = button(copy.resetYes, eraseRecord, "danger");
      yes.id = "reset-yes";
      section.append(
        element("p", copy.resetAsk, "reset-ask"),
        box(
          "row",
          yes,
          button(
            copy.resetNo,
            () => {
              confirmingReset = false;
              render("reset");
            },
            "secondary",
          ),
        ),
      );
    } else {
      const ask = button(
        copy.reset,
        () => {
          confirmingReset = true;
          render("reset-yes");
        },
        "secondary",
      );
      ask.id = "reset";
      section.append(ask);
    }
    return section;
  }

  function homeView() {
    const copy = COPY[lang];
    const current =
      episodes.find((episode) => !isComplete(store.progress, episode)) ?? episodes.at(-1);
    const hero = element("section", undefined, "hero");
    const heading = element("h1", copy.heading);
    heading.id = "view-title";
    heading.tabIndex = -1;
    hero.append(element("p", copy.pageTitle, "eyebrow"), heading, element("p", copy.lead, "lead"));
    const list = element("section", undefined, "episodes");
    list.append(element("h2", copy.episodes), ...episodes.map(episodeCard));
    return [
      hero,
      box("fiction-note", element("strong", copy.fictional), element("p", copy.fictionalDetail)),
      list,
      mapSection(current, copy.mapHeading),
      caseSection(),
      recordSection(),
    ];
  }

  // ---- エピソード ----

  function stepList(episode, cursor) {
    const copy = COPY[lang];
    const list = element("ol", undefined, "steps");
    list.setAttribute("aria-label", copy.steps);
    episode.checkpoints.forEach((checkpoint, index) => {
      const status = statusOf(store.progress, episode, checkpoint.id);
      const step = button("", () => goTo(checkpoint.id), `step is-${status}`);
      step.disabled = status === "locked";
      if (cursor === checkpoint.id) step.setAttribute("aria-current", "step");
      step.append(
        element("span", status === "done" ? "✓" : String(index + 1), "step-number"),
        element("span", checkpoint.title[lang], "step-title"),
      );
      if (status !== "current")
        step.append(
          element("span", status === "done" ? copy.status.done : copy.stepLocked, "sr-only"),
        );
      const item = element("li");
      item.append(step);
      list.append(item);
    });
    return list;
  }

  function briefingView(episode) {
    const copy = COPY[lang];
    const started = isStarted(store.progress, episode);
    const section = element("section", undefined, "panel");
    section.append(
      element("h2", copy.briefing),
      ...paragraphs(episode.briefing.map((text) => text[lang])),
    );
    const begin = button(
      started ? copy.continue : copy.begin,
      () => goTo(currentCheckpoint(store.progress, episode)?.id ?? "ending"),
      "primary",
    );
    return [section, box("row", begin), mapSection(episode, copy.mapStart)];
  }

  function evidencePanel(episode, checkpoint, record, disabled) {
    const copy = COPY[lang];
    const views = checkpoint.views;
    const active = views.find((view) => view.id === tabs.get(checkpoint.id)) ?? views[0];
    const panel = element("section", undefined, "evidence");
    const heading = box("evidence-heading", element("h3", copy.evidence));
    heading.append(
      element("span", active.real ? copy.realBadge : copy.dataBadge, active.real ? "tag" : "badge"),
    );
    const tabList = box("tabs");
    tabList.setAttribute("role", "tablist");
    tabList.setAttribute("aria-label", copy.evidence);
    const choose = (view) => {
      tabs.set(checkpoint.id, view.id);
      render(`tab-${view.id}`);
    };
    views.forEach((view, index) => {
      const tab = button(view.title[lang], () => choose(view), "tab");
      tab.id = `tab-${view.id}`;
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", String(view === active));
      tab.setAttribute("aria-controls", "evidence-body");
      tab.tabIndex = view === active ? 0 : -1;
      tab.addEventListener("keydown", (event) => {
        const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
        if (!step) return;
        event.preventDefault();
        choose(views[(index + step + views.length) % views.length]);
      });
      tabList.append(tab);
    });
    const body = box("evidence-body");
    body.id = "evidence-body";
    body.setAttribute("role", "tabpanel");
    body.setAttribute("aria-labelledby", `tab-${active.id}`);
    if (active.lead) body.append(element("p", active.lead[lang], "quiet"));
    body.append(
      active.kind === "graph"
        ? graphPanel(episode, checkpoint, active, record, disabled)
        : EVIDENCE_VIEWS[active.kind](active, { lang, copy }),
    );
    panel.append(heading, tabList, body);
    return panel;
  }

  function graphPanel(episode, checkpoint, graph, record, disabled) {
    const copy = COPY[lang];
    const ui = graphUi(graph.id);
    // 理由を答える段階でも、特定した結果はグラフに残す。
    const parts = checkpoint.check.parts;
    const answer = record.answers.check;
    const editable = !disabled && record.phase === "check";
    return graphView(graph, {
      copy,
      lang,
      ui,
      portrait: portrait.matches,
      marks: new Map(
        parts.flatMap((part) => graphMarks(part, answerOf(part, answer), graph.id, { copy, lang })),
      ),
      onSelect(id) {
        ui.selected = id;
        ui.cursor = id;
        ui.opened.add(id);
        render(`node-${graph.id}-${id}`);
      },
      actions: (nodeId) =>
        editable
          ? parts.flatMap((part) =>
              graphActions(part, answerOf(part, answer), nodeId, {
                copy,
                checkpoint,
                graphId: graph.id,
                change: changePart(episode, checkpoint, part),
              }),
            )
          : [],
    });
  }

  function changePart(episode, checkpoint, part) {
    return (value, focusId) => {
      const record = recordOf(store.progress, episode, checkpoint.id);
      const answer = { ...record.answers[record.phase], [part.id]: value };
      store.save(saveDraft(store.progress, episode, checkpoint.id, answer));
      if (!focusId) return;
      verdict = null;
      render(focusId);
    };
  }

  function answerForms(episode, checkpoint, phase, record, disabled) {
    const copy = COPY[lang];
    return checkpoint[phase].parts.map((part) =>
      ANSWER_FORMS[part.type](part, answerOf(part, record.answers[phase]), {
        copy,
        lang,
        checkpoint,
        phase,
        disabled,
        graphUi,
        change: changePart(episode, checkpoint, part),
      }),
    );
  }

  function hintBox(episode, checkpoint, record) {
    const copy = COPY[lang];
    const { hints } = checkpoint[record.phase];
    const shown = record.hints[record.phase];
    const area = box("hints");
    if (shown > 0) {
      const list = element("ol");
      for (const hint of hints.slice(0, shown)) list.append(element("li", hint[lang]));
      area.append(element("h4", copy.hintsHeading), list);
    }
    if (shown < hints.length) {
      const more = button(
        fill(copy.hint, { shown, total: hints.length }),
        () => {
          store.save(takeHint(store.progress, episode, checkpoint.id));
          say(hints[shown][lang]);
          render("hint");
        },
        "text-button",
      );
      more.id = "hint";
      area.append(more);
    }
    return area;
  }

  function verdictBox() {
    const copy = COPY[lang];
    const area = box(
      `verdict ${verdict.ok ? "is-ok" : "is-miss"}`,
      element("p", verdict.ok ? copy.whyOpen : copy.verdict[verdict.reason]),
    );
    if (verdict.note) area.append(element("p", verdict.note[lang]));
    return area;
  }

  function taskPanel(episode, checkpoint, record) {
    const copy = COPY[lang];
    const step = checkpoint[record.phase];
    const prompt = element("section", undefined, "task-prompt");
    const heading = element("h3", record.phase === "check" ? copy.stepCheck : copy.stepWhy);
    heading.id = "task-title";
    heading.tabIndex = -1;
    const phases = box("phases");
    phases.setAttribute("aria-hidden", "true");
    for (const phase of PHASES)
      phases.append(
        element("span", undefined, phase === record.phase || phase === "check" ? "is-on" : ""),
      );
    prompt.append(
      ...(verdict?.ok ? [verdictBox()] : []),
      phases,
      heading,
      element("p", step.prompt[lang]),
    );

    const form = element("form", undefined, "task-form");
    form.noValidate = true;
    const send = element("button", copy.submit, "primary");
    send.type = "submit";
    send.id = "submit";
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      submitAnswer(episode, checkpoint);
    });
    form.append(
      ...answerForms(episode, checkpoint, record.phase, record, false),
      ...(verdict && !verdict.ok ? [verdictBox()] : []),
      send,
      hintBox(episode, checkpoint, record),
    );
    return { prompt, form };
  }

  function explanationPanel(checkpoint) {
    const copy = COPY[lang];
    const { body, real, sources } = checkpoint.explanation;
    const section = element("section", undefined, "panel explanation");
    const heading = element("h3", copy.explanation);
    heading.id = "explanation-title";
    heading.tabIndex = -1;
    section.append(
      heading,
      box("explanation-body", ...paragraphs(body.map((text) => text[lang]))),
      box(
        "real-case",
        element("h4", copy.realCase),
        element("p", real[lang]),
        sourceList(sources, copy.sources),
      ),
    );
    return section;
  }

  function submittedAnswers(episode, checkpoint, record) {
    const copy = COPY[lang];
    const section = element("section", undefined, "submitted");
    section.append(element("h3", copy.yourAnswer));
    for (const phase of PHASES)
      section.append(
        element("h4", phase === "check" ? copy.stepCheck : copy.stepWhy),
        element("p", checkpoint[phase].prompt[lang], "quiet"),
        ...answerForms(episode, checkpoint, phase, record, true),
      );
    return section;
  }

  function checkpointView(episode, checkpoint) {
    const copy = COPY[lang];
    const index = episode.checkpoints.indexOf(checkpoint);
    const record = recordOf(store.progress, episode, checkpoint.id);
    openAnswered(checkpoint, record.answers);
    const solved = record.phase === "done";
    const intro = element("section", undefined, "checkpoint-intro");
    const heading = element("h2", checkpoint.title[lang]);
    heading.id = "checkpoint-title";
    heading.tabIndex = -1;
    intro.append(
      box(
        "checkpoint-meta",
        element("span", fill(copy.checkpoint, { number: index + 1 }), "eyebrow"),
        element("span", copy.viewpoints[checkpoint.viewpoint], "tag"),
        element("span", checkpoint.time, "clock"),
      ),
      heading,
      ...paragraphs(checkpoint.story.map((text) => text[lang])),
    );
    const evidence = evidencePanel(episode, checkpoint, record, solved);
    if (!solved) {
      const { prompt, form } = taskPanel(episode, checkpoint, record);
      return [intro, box("workbench", prompt, evidence, form)];
    }
    const following = episode.checkpoints[index + 1];
    const next = button(
      following ? copy.next : copy.finish,
      () => goTo(following?.id ?? "ending"),
      "primary",
    );
    next.id = "next";
    return [
      intro,
      explanationPanel(checkpoint),
      box("row", next),
      box("workbench is-review", evidence, submittedAnswers(episode, checkpoint, record)),
    ];
  }

  function endingView(episode) {
    const copy = COPY[lang];
    const section = element("section", undefined, "panel");
    const heading = element("h2", copy.ending);
    heading.id = "checkpoint-title";
    heading.tabIndex = -1;
    section.append(heading, ...paragraphs(episode.ending.map((text) => text[lang])));
    const total = { misses: 0, hints: 0 };
    const rows = episode.checkpoints.map((checkpoint) => {
      const { tries, hints } = recordOf(store.progress, episode, checkpoint.id);
      // 通った回も tries に入るので、段階の数を引いた残りが外した回数になる。
      const misses = tries.check + tries.why - PHASES.length;
      const used = hints.check + hints.why;
      total.misses += misses;
      total.hints += used;
      return [checkpoint.title[lang], misses, used];
    });
    const table = EVIDENCE_VIEWS.table(
      {
        title: { [lang]: copy.endingRecord },
        columns: [copy.step, copy.endingTries, copy.endingHints].map((text) => ({ [lang]: text })),
        rows: [...rows, [copy.endingTotal, total.misses, total.hints]].map(
          ([title, misses, used]) => ({
            cells: [
              title,
              fill(copy.times, { count: misses }),
              fill(copy.count, { count: used }),
            ].map((text) => ({ [lang]: text })),
          }),
        ),
      },
      { lang, copy },
    );
    const record = element("section", undefined, "panel");
    record.append(element("h2", copy.endingRecord), table, element("p", copy.recordNote, "quiet"));
    return [
      section,
      mapSection(episode, copy.mapEnd),
      record,
      box(
        "row",
        button(copy.backHome, () => leaveEpisode(), "primary"),
      ),
    ];
  }

  function episodeView({ episode, cursor }) {
    const copy = COPY[lang];
    const top = element("header", undefined, "episode-top");
    const heading = element("h1", episode.title[lang]);
    heading.id = "view-title";
    heading.tabIndex = -1;
    top.append(
      button(copy.backToLab, () => leaveEpisode(), "text-button"),
      element("p", fill(copy.episodeNumber, { number: episode.number }), "eyebrow"),
      heading,
      stepList(episode, cursor),
    );
    if (cursor === "briefing") return [top, ...briefingView(episode)];
    if (cursor === "ending") return [top, ...endingView(episode)];
    return [
      top,
      ...checkpointView(
        episode,
        episode.checkpoints.find((checkpoint) => checkpoint.id === cursor),
      ),
    ];
  }

  // ---- 操作 ----

  function say(text) {
    byId("live").textContent = text;
  }

  function syncUrl(push) {
    const url = new URL(location.href);
    url.searchParams.set("lang", lang);
    if (place) url.searchParams.set("episode", place.episode.id);
    else url.searchParams.delete("episode");
    history[push ? "pushState" : "replaceState"](null, "", url);
  }

  function openEpisode(episode) {
    place = { episode, cursor: resumeCursor(episode) };
    verdict = null;
    syncUrl(true);
    render("view-title", { top: true });
  }

  function leaveEpisode() {
    place = null;
    verdict = null;
    syncUrl(true);
    render("view-title", { top: true });
  }

  function goTo(cursor) {
    place = { ...place, cursor };
    verdict = null;
    render("checkpoint-title", { reveal: true });
  }

  function submitAnswer(episode, checkpoint) {
    const copy = COPY[lang];
    const record = recordOf(store.progress, episode, checkpoint.id);
    const result = submit(store.progress, episode, checkpoint.id, record.answers[record.phase]);
    store.save(result.progress);
    verdict = result.verdict;
    const solved = recordOf(store.progress, episode, checkpoint.id).phase === "done";
    say(
      verdict.ok
        ? `${copy.verdict.correct} ${solved ? copy.solved : copy.whyOpen}`
        : [copy.verdict[verdict.reason], verdict.note?.[lang]].filter(Boolean).join(" "),
    );
    if (!verdict.ok) render("submit");
    else render(solved ? "explanation-title" : "task-title", { reveal: true });
  }

  function eraseRecord() {
    store.reset();
    graphs.clear();
    tabs.clear();
    confirmingReset = false;
    notice = store.problem;
    render("reset");
    say(COPY[lang].resetDone);
  }

  function setLanguage(next) {
    lang = next;
    syncUrl(false);
    say("");
    render(next);
  }

  function render(focusId, { reveal = false, top = false } = {}) {
    const copy = COPY[lang];
    document.documentElement.lang = lang;
    document.title = `${place ? `${place.episode.title[lang]} | ` : ""}${copy.pageTitle} | TenkaCloud`;
    document.querySelector('meta[name="description"]').content = copy.pageDescription;
    byId("home").setAttribute("aria-label", copy.home);
    byId("home").href = `../?lang=${lang}`;
    byId("games").textContent = copy.games;
    byId("games").href =
      `../portal-demo/?demo=1&goto=${encodeURIComponent(`/problems?lang=${lang}`)}`;
    byId("language").setAttribute("aria-label", copy.language);
    for (const locale of ["ja", "en"])
      byId(locale).setAttribute("aria-pressed", String(lang === locale));
    const problem = notice ?? store.problem;
    byId("app").replaceChildren(
      ...(problem ? [element("p", copy[problem], "notice")] : []),
      ...(place ? episodeView(place) : homeView()),
    );
    byId("footer-note").replaceChildren(
      `${copy.fictionalDetail} ${copy.recordNote} `,
      link(copy.home, `../?lang=${lang}`),
    );
    if (top) window.scrollTo(0, 0);
    const target = focusId ? byId(focusId) : null;
    target?.focus({ preventScroll: !reveal });
    if (reveal) target?.scrollIntoView({ block: "start" });
  }

  byId("ja").addEventListener("click", () => setLanguage("ja"));
  byId("en").addEventListener("click", () => setLanguage("en"));
  portrait.addEventListener("change", () => render(document.activeElement?.id));
  window.addEventListener("popstate", () => {
    lang = chooseLanguage(location.search, navigator.languages);
    place = placeFromUrl();
    verdict = null;
    render();
  });
  render();
}
