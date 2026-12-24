// 採点と進み具合の規則。画面 (DOM) と保存先を知らない純粋な関数だけを置く。
// エピソードは引数で受け取るので、話を足してもこのファイルは変えない。

export const PHASES = ["check", "why"];
// 数値の回答欄は候補を数えられない。1,000 通りとみなして、当てずっぽうの広さを計算する。
const NUMBER_SPACE = 1000;

export function normalizeText(value) {
  return String(value ?? "")
    .normalize("NFKC")
    .replace(/[‐‑‒–—−ー]/g, "-")
    .trim()
    .replace(/^["'`「]+|["'`」]+$/g, "")
    .replace(/\(\s*\)$/, "")
    .toLowerCase();
}

export function parseAmount(value) {
  const text = String(value ?? "")
    .normalize("NFKC")
    .replace(/[,_\s、]/g, "")
    .replace(/[a-z]+$/i, "");
  return /^\d+(?:\.\d+)?$/.test(text) ? Number(text) : Number.NaN;
}

const same = (left, right) =>
  left.length === right.length && left.every((id) => right.includes(id));
const product = (numbers) => numbers.reduce((total, count) => total * count, 1);

export function graphOf(checkpoint, viewId) {
  const graph = checkpoint.views.find((view) => view.id === viewId && view.kind === "graph");
  if (!graph) throw new Error(`Unknown graph view: ${viewId}`);
  return graph;
}

export function outgoing(graph, nodeId) {
  return graph.edges.filter((edge) => edge.from === nodeId);
}

function descendants(graph, nodeId) {
  return outgoing(graph, nodeId).reduce(
    (total, edge) => total + 1 + descendants(graph, edge.to),
    0,
  );
}

const subsets = (options) =>
  Array.from({ length: 2 ** options.length }, (_, mask) =>
    options.filter((_option, index) => mask & (1 << index)),
  );

export function planCost(part, chosen) {
  return part.options
    .filter((option) => chosen.includes(option.id))
    .reduce((total, option) => total + option.cost, 0);
}

function planCovers(part, chosen) {
  const covered = part.options
    .filter((option) => chosen.includes(option.id))
    .flatMap((option) => option.covers);
  return part.goals.every((goal) => covered.includes(goal.id));
}

// 回答欄の種類。space は「当てずっぽうで正解する確率の逆数」で、テストが下限を守らせる。
const PART_TYPES = {
  // グラフの出発点から、行き先と手がかりを 1 ホップずつ選ぶ。
  trail: {
    empty: () => [],
    complete: (_part, value) => value.length > 0 && value.every((hop) => hop.node && hop.clue),
    correct: (part, value) =>
      value.length === part.answer.length &&
      value.every(
        (hop, index) =>
          hop.node === part.answer[index].node && part.answer[index].clues.includes(hop.clue),
      ),
    tokens: (_part, value) => value.flatMap((hop) => [hop.node, `clue:${hop.clue}`]),
    space: (part, checkpoint) =>
      (descendants(graphOf(checkpoint, part.view), part.start) *
        part.clues.length ** part.answer.length) /
      product(part.answer.map((hop) => hop.clues.length)),
  },
  // あてはまるものを、過不足なくすべて選ぶ。いくつあるかは画面に出さない。
  select: {
    empty: () => [],
    complete: (_part, value) => value.length > 0,
    correct: (part, value) => same(value, part.answer),
    tokens: (_part, value) => value,
    space: (part) => 2 ** part.options.length - 1,
  },
  // 記録から読み取った名前や、計算した数を書き込む。
  fields: {
    empty: () => ({}),
    complete: (part, value) => part.fields.every((field) => normalizeText(value[field.id]) !== ""),
    correct: (part, value) =>
      part.fields.every((field) =>
        field.kind === "number"
          ? Math.abs(parseAmount(value[field.id]) - field.answer) < 1e-9
          : field.accept.some((text) => normalizeText(text) === normalizeText(value[field.id])),
      ),
    tokens: (part, value) =>
      part.fields.map(
        (field) =>
          `${field.id}=${field.kind === "number" ? parseAmount(value[field.id]) : normalizeText(value[field.id])}`,
      ),
    space: (part) =>
      product(
        part.fields.map((field) =>
          field.kind === "number" ? NUMBER_SPACE : field.candidates.length,
        ),
      ),
  },
  // 左の項目それぞれに、右の候補から 1 つを対応させる。
  match: {
    empty: () => ({}),
    complete: (part, value) => part.items.every((item) => value[item.id]),
    correct: (part, value) => part.items.every((item) => value[item.id] === item.answer),
    tokens: (part, value) => part.items.map((item) => `${item.id}=${value[item.id]}`),
    space: (part) => part.options.length ** part.items.length,
  },
  // 決まった人手の中で、すべての段階を守れる組み合わせを作る。
  plan: {
    empty: () => [],
    complete: (_part, value) => value.length > 0,
    correct: (part, value) => planCost(part, value) <= part.budget && planCovers(part, value),
    tokens: (_part, value) => value,
    space: (part) => {
      const all = subsets(part.options.map((option) => option.id));
      const valid = all.filter((set) => PART_TYPES.plan.correct(part, set)).length;
      return valid === 0 ? 0 : all.length / valid;
    },
  },
};

function typeOf(part) {
  const type = PART_TYPES[part.type];
  if (!type) throw new Error(`Unknown answer type: ${part.type}`);
  return type;
}

export const emptyValue = (part) => typeOf(part).empty();
export const answerOf = (part, answer) => answer?.[part.id] ?? emptyValue(part);
export const isCorrectPart = (part, value) => typeOf(part).correct(part, value);

/** 当てずっぽうで通る確率の逆数。テストはこれが十分に大きいことを確かめる。 */
export function answerSpace(checkpoint, phase) {
  return product(checkpoint[phase].parts.map((part) => typeOf(part).space(part, checkpoint)));
}

/**
 * どこが違うかは返さない。1 か所ずつ試して正解を割り出せてしまうため、返すのは
 * 正誤と、作者が書いた「考え直すきっかけ」だけにする。
 */
export function grade(checkpoint, phase, answer) {
  const step = checkpoint[phase];
  const values = step.parts.map((part) => [part, answerOf(part, answer)]);
  if (!values.every(([part, value]) => typeOf(part).complete(part, value)))
    return { ok: false, reason: "incomplete" };
  if (values.some(([part, value]) => part.type === "plan" && planCost(part, value) > part.budget))
    return { ok: false, reason: "over-budget" };
  if (values.every(([part, value]) => isCorrectPart(part, value)))
    return { ok: true, reason: "correct" };
  const tokens = values.flatMap(([part, value]) => typeOf(part).tokens(part, value));
  const mistake = (step.mistakes ?? []).find((entry) => tokens.includes(entry.when));
  return { ok: false, reason: "mismatch", note: mistake?.say ?? null };
}

// ---- 進み具合 ----

export const emptyProgress = () => ({ version: 1, episodes: {} });

const freshRecord = () => ({
  phase: "check",
  tries: { check: 0, why: 0 },
  hints: { check: 0, why: 0 },
  answers: { check: {}, why: {} },
});

const isObject = (value) => typeof value === "object" && value !== null && !Array.isArray(value);
const isCount = (value) => Number.isInteger(value) && value >= 0;

function isRecord(record) {
  return (
    isObject(record) &&
    [...PHASES, "done"].includes(record.phase) &&
    ["tries", "hints"].every(
      (key) => isObject(record[key]) && PHASES.every((phase) => isCount(record[key][phase])),
    ) &&
    isObject(record.answers) &&
    PHASES.every((phase) => isObject(record.answers[phase]))
  );
}

/** 保存した文字列を読む。形が違えば null を返し、呼び出し側が利用者に知らせる。 */
export function parseProgress(text) {
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  const valid =
    isObject(value) &&
    value.version === 1 &&
    isObject(value.episodes) &&
    Object.values(value.episodes).every(
      (episode) => isObject(episode) && Object.values(episode).every(isRecord),
    );
  return valid ? value : null;
}

export function recordOf(progress, episode, checkpointId) {
  return progress.episodes[episode.id]?.[checkpointId] ?? freshRecord();
}

function withRecord(progress, episode, checkpointId, change) {
  const record = { ...recordOf(progress, episode, checkpointId), ...change };
  return {
    ...progress,
    episodes: {
      ...progress.episodes,
      [episode.id]: { ...progress.episodes[episode.id], [checkpointId]: record },
    },
  };
}

export const isSolved = (progress, episode, checkpoint) =>
  recordOf(progress, episode, checkpoint.id).phase === "done";

/** 前のチェックポイントを終えるまで、次は開かない。 */
export function statusOf(progress, episode, checkpointId) {
  const index = episode.checkpoints.findIndex((checkpoint) => checkpoint.id === checkpointId);
  if (index < 0) throw new Error(`Unknown checkpoint: ${checkpointId}`);
  if (isSolved(progress, episode, episode.checkpoints[index])) return "done";
  return episode.checkpoints.slice(0, index).every((prior) => isSolved(progress, episode, prior))
    ? "current"
    : "locked";
}

export const solvedCount = (progress, episode) =>
  episode.checkpoints.filter((checkpoint) => isSolved(progress, episode, checkpoint)).length;
export const isComplete = (progress, episode) =>
  solvedCount(progress, episode) === episode.checkpoints.length;
export const isStarted = (progress, episode) =>
  Object.keys(progress.episodes[episode.id] ?? {}).length > 0;
export const currentCheckpoint = (progress, episode) =>
  episode.checkpoints.find((checkpoint) => !isSolved(progress, episode, checkpoint)) ?? null;

/** 書きかけの回答。読み直しても消えないように、出す前から保存する。 */
export function saveDraft(progress, episode, checkpointId, answer) {
  if (statusOf(progress, episode, checkpointId) !== "current") return progress;
  const record = recordOf(progress, episode, checkpointId);
  return withRecord(progress, episode, checkpointId, {
    answers: { ...record.answers, [record.phase]: answer },
  });
}

export function takeHint(progress, episode, checkpointId) {
  if (statusOf(progress, episode, checkpointId) !== "current") return progress;
  const record = recordOf(progress, episode, checkpointId);
  const checkpoint = episode.checkpoints.find((entry) => entry.id === checkpointId);
  const limit = checkpoint[record.phase].hints.length;
  const shown = Math.min(limit, record.hints[record.phase] + 1);
  return withRecord(progress, episode, checkpointId, {
    hints: { ...record.hints, [record.phase]: shown },
  });
}

export function submit(progress, episode, checkpointId, answer) {
  if (statusOf(progress, episode, checkpointId) !== "current")
    return { progress, verdict: { ok: false, reason: "locked" } };
  const { phase, tries, answers } = recordOf(progress, episode, checkpointId);
  const checkpoint = episode.checkpoints.find((entry) => entry.id === checkpointId);
  const verdict = grade(checkpoint, phase, answer);
  const counted = verdict.ok || verdict.reason === "mismatch";
  return {
    verdict,
    progress: withRecord(progress, episode, checkpointId, {
      phase: verdict.ok ? (phase === "check" ? "why" : "done") : phase,
      tries: { ...tries, [phase]: tries[phase] + (counted ? 1 : 0) },
      answers: { ...answers, [phase]: answer },
    }),
  };
}

// ---- 知識マップ ----

/**
 * マップで置く列。前提の深さを基本に、次に必要になる項目のすぐ手前まで寄せて、
 * 線がほかの項目の裏を通らないようにする。輪や知らない前提があれば止める。
 */
export function conceptLayers(concepts) {
  const byId = new Map(concepts.map((concept) => [concept.id, concept]));
  const layers = new Map();
  function depth(id, path) {
    if (path.includes(id)) throw new Error(`Concept cycle: ${[...path, id].join(" > ")}`);
    const concept = byId.get(id);
    if (!concept) throw new Error(`Unknown concept: ${id}`);
    if (!layers.has(id))
      layers.set(
        id,
        concept.requires.reduce((max, prior) => Math.max(max, depth(prior, [...path, id]) + 1), 0),
      );
    return layers.get(id);
  }
  for (const concept of concepts) depth(concept.id, []);
  for (const { id } of [...concepts].sort((a, b) => layers.get(b.id) - layers.get(a.id))) {
    const followers = concepts.filter((concept) => concept.requires.includes(id));
    if (followers.length > 0)
      layers.set(id, Math.min(...followers.map((concept) => layers.get(concept.id))) - 1);
  }
  return layers;
}

/** done = 解いた場面で学んだもの、now = この話で学ぶもの、next = 前提がそろったもの。 */
export function conceptStatus(concepts, episodes, progress, episode) {
  const done = new Set(
    episodes.flatMap((entry) =>
      entry.checkpoints
        .filter((checkpoint) => isSolved(progress, entry, checkpoint))
        .flatMap((checkpoint) => checkpoint.teaches),
    ),
  );
  const now = new Set(episode.checkpoints.flatMap((checkpoint) => checkpoint.teaches));
  const reached = (id) => done.has(id) || now.has(id);
  return new Map(
    concepts.map(({ id, requires }) => {
      if (done.has(id)) return [id, "done"];
      if (now.has(id)) return [id, "now"];
      return [id, requires.every(reached) ? "next" : "later"];
    }),
  );
}

// ---- 取引グラフ ----

/** 送り先がすべて見えているアドレス。最初から見えている分は、開く操作を求めない。 */
export const isOpened = (graph, opened, nodeId) =>
  graph.open ||
  opened.has(nodeId) ||
  outgoing(graph, nodeId).every((edge) => graph.start.includes(edge.to));

/** 開いたアドレスの送り先だけを見せる。最初から全体を見せると、追う練習にならない。 */
export function revealedNodes(graph, opened) {
  if (graph.open) return new Set(graph.nodes.map((node) => node.id));
  const shown = new Set(graph.start);
  let grew = true;
  while (grew) {
    grew = false;
    for (const edge of graph.edges) {
      if (!shown.has(edge.from) || !opened.has(edge.from) || shown.has(edge.to)) continue;
      shown.add(edge.to);
      grew = true;
    }
  }
  return shown;
}
