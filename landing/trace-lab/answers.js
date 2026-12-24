import { fill } from "./copy.js?v=aac25d202e";
import { box, button, element, externalLink } from "./dom.js?v=aac25d202e";
import { graphOf, outgoing, planCost } from "./engine.js?v=aac25d202e";

// 描き直したあとも同じ欄にフォーカスを戻せるように、id は中身から決める。
const fieldId = ({ phase }, part, key) => `answer-${phase}-${part.id}-${key}`;

function selectBox(id, options, value, labels, change) {
  const { label, choose, disabled } = labels;
  const select = element("select");
  select.id = id;
  select.disabled = disabled;
  select.append(new Option(choose, ""));
  for (const option of options) select.append(new Option(option.text, option.id));
  select.value = value ?? "";
  select.addEventListener("change", () => change(select.value));
  const caption = element("label", label);
  caption.htmlFor = id;
  return [caption, select];
}

function checkOption({ id, label, detail, meta, checked, disabled, className, change }) {
  const row = element("label", undefined, className);
  const input = element("input");
  input.id = id;
  input.type = "checkbox";
  input.checked = checked;
  input.disabled = disabled;
  input.addEventListener("change", () => change(input.checked));
  const text = box("choice-text", element("span", label, "choice-label"));
  if (detail) text.append(element("span", detail, "choice-detail"));
  row.append(input, text);
  if (meta) row.append(element("span", meta, "choice-meta"));
  return row;
}

const toggled = (list, id, on) => (on ? [...list, id] : list.filter((entry) => entry !== id));

function trailForm(part, hops, context) {
  const { copy, lang, checkpoint, disabled, change, graphUi } = context;
  const graph = graphOf(checkpoint, part.view);
  const list = element("ol", undefined, "trail");
  const first = element("li", undefined, "trail-start");
  first.append(element("span", copy.trailStart, "quiet"), element("strong", part.start));
  list.append(first);
  const clueId = (index) => fieldId(context, part, `clue-${index}`);
  const nextId = fieldId(context, part, "next");
  hops.forEach((hop, index) => {
    const item = element("li");
    const edge = graph.edges.find((entry) => entry.to === hop.node);
    const head = box(
      "trail-node",
      element("span", fill(copy.trailHop, { number: index + 1 }), "quiet"),
      element("strong", hop.node),
      element("span", edge.tx, "quiet"),
    );
    if (!disabled)
      head.append(
        button(
          fill(copy.removeHop, { id: hop.node }),
          () => change(hops.slice(0, index), nextId),
          "text-button",
        ),
      );
    item.append(
      head,
      ...selectBox(
        clueId(index),
        part.clues.map((clue) => ({ id: clue.id, text: clue.label[lang] })),
        hop.clue,
        { label: copy.trailClue, choose: copy.choose, disabled },
        // 描き直さないと、次の操作が選ぶ前の経路を元に保存し、選んだ手がかりが消える。
        (clue) =>
          change(
            hops.map((entry, at) => (at === index ? { ...entry, clue } : entry)),
            clueId(index),
          ),
      ),
    );
    list.append(item);
  });
  const wrapper = box("trail-form", list);
  if (disabled) return wrapper;
  const last = hops.at(-1)?.node ?? part.start;
  const nextEdges = outgoing(graph, last);
  const picker = box("trail-next");
  picker.id = nextId;
  picker.tabIndex = -1;
  if (nextEdges.length === 0)
    picker.append(element("p", fill(copy.trailEnd, { id: last }), "quiet"));
  else if (!graphUi(part.view).opened.has(last))
    picker.append(element("p", fill(copy.trailOpenFirst, { id: last }), "quiet"));
  else {
    picker.append(element("span", copy.trailNext, "quiet"));
    for (const edge of nextEdges)
      picker.append(
        button(
          edge.to,
          () => change([...hops, { node: edge.to, clue: "" }], clueId(hops.length)),
          "chip",
        ),
      );
  }
  wrapper.append(picker);
  return wrapper;
}

function selectForm(part, chosen, context) {
  const { copy, lang, disabled, change } = context;
  const group = element("fieldset", undefined, part.compact ? "chips" : "choices");
  group.append(element("legend", part.label?.[lang] ?? copy.selectAll));
  for (const option of part.options) {
    const id = fieldId(context, part, option.id);
    group.append(
      checkOption({
        id,
        label: option.label[lang],
        checked: chosen.includes(option.id),
        disabled,
        className: part.compact ? "chip-choice" : "choice",
        change: (on) => change(toggled(chosen, option.id, on), id),
      }),
    );
  }
  return group;
}

function fieldsForm(part, value, context) {
  const { lang, disabled, change } = context;
  const form = box("fields");
  for (const field of part.fields) {
    const id = fieldId(context, part, field.id);
    const label = element("label", field.label[lang]);
    label.htmlFor = id;
    const input = element("input");
    input.id = id;
    input.type = "text";
    input.value = value[field.id] ?? "";
    input.placeholder = field.example[lang];
    input.disabled = disabled;
    input.autocomplete = "off";
    input.spellcheck = false;
    input.setAttribute("autocapitalize", "off");
    if (field.kind === "number") input.inputMode = "decimal";
    // 入力のたびに描き直すと、日本語入力の変換が途切れる。保存だけする。
    input.addEventListener("input", () => {
      value = { ...value, [field.id]: input.value };
      change(value);
    });
    const line = box("field-line", input);
    if (field.unit) line.append(element("span", field.unit, "quiet"));
    form.append(box("field", label, line));
  }
  return form;
}

function matchForm(part, value, context) {
  const { copy, lang, disabled, change } = context;
  const form = box("matches");
  for (const item of part.items) {
    // 狭い画面では閉じた選択欄の文字が切れるので、選んだ中身を下に全文で出す。
    const picked = element("p", undefined, "picked");
    const showPicked = (id) => {
      const option = part.options.find((entry) => entry.id === id);
      picked.textContent = (option?.description ?? option?.label)?.[lang] ?? "";
    };
    showPicked(value[item.id]);
    form.append(
      box(
        "match",
        ...selectBox(
          fieldId(context, part, item.id),
          part.options.map((option) => ({ id: option.id, text: option.label[lang] })),
          value[item.id],
          { label: item.label[lang], choose: copy.choose, disabled },
          (option) => {
            value = { ...value, [item.id]: option };
            showPicked(option);
            change(value);
          },
        ),
        picked,
      ),
    );
  }
  const described = part.options.filter((option) => option.description);
  if (described.length > 0) {
    const notes = element("details", undefined, "option-notes");
    notes.open = !disabled;
    const list = element("dl", undefined, "terms");
    for (const option of described)
      list.append(
        box(
          "",
          element("dt", option.label[lang]),
          element("dd", option.description[lang]),
          externalLink(fill(copy.techniqueLink, { id: option.id }), option.url, "option-link"),
        ),
      );
    notes.append(element("summary", copy.options), list);
    form.append(notes);
  }
  return form;
}

function planForm(part, chosen, context) {
  const { copy, lang, disabled, change } = context;
  const used = planCost(part, chosen);
  const meter = box(
    "plan-meter",
    element("strong", fill(copy.planUsed, { used, budget: part.budget })),
  );
  const bar = element("progress");
  bar.max = part.budget;
  bar.value = Math.min(used, part.budget);
  bar.setAttribute("aria-hidden", "true");
  meter.append(bar);
  meter.classList.toggle("is-over", used > part.budget);
  const group = element("fieldset", undefined, "choices");
  group.append(element("legend", copy.selectAll, "sr-only"));
  for (const option of part.options) {
    const id = fieldId(context, part, option.id);
    group.append(
      checkOption({
        id,
        label: option.label[lang],
        detail: option.detail[lang],
        meta: fill(copy.planCost, { cost: option.cost }),
        checked: chosen.includes(option.id),
        disabled,
        className: "choice",
        change: (on) => change(toggled(chosen, option.id, on), id),
      }),
    );
  }
  return box("plan", meter, group);
}

/**
 * 回答欄を作る。change(value, focusId) は値を保存する。focusId を渡したときだけ画面を
 * 描き直し、その欄にフォーカスを戻す。
 */
export const ANSWER_FORMS = {
  trail: trailForm,
  select: selectForm,
  fields: fieldsForm,
  match: matchForm,
  plan: planForm,
};

/** グラフで選んだアドレスを、回答へ入れたり外したりするボタン。 */
export function graphActions(part, value, nodeId, context) {
  const { copy, checkpoint, graphId, change } = context;
  const focus = `node-${graphId}-${nodeId}`;
  if (part.type === "trail" && part.view === graphId) {
    const index = value.findIndex((hop) => hop.node === nodeId);
    if (index >= 0)
      return [
        button(
          fill(copy.removeHop, { id: nodeId }),
          () => change(value.slice(0, index), focus),
          "secondary",
        ),
      ];
    const last = value.at(-1)?.node ?? part.start;
    const follows = outgoing(graphOf(checkpoint, part.view), last).some(
      (edge) => edge.to === nodeId,
    );
    return follows
      ? [
          button(
            fill(copy.addHop, { id: nodeId }),
            () => change([...value, { node: nodeId, clue: "" }], focus),
            "secondary is-add",
          ),
        ]
      : [];
  }
  if (part.type === "select" && part.options.some((option) => option.id === nodeId)) {
    const chosen = value.includes(nodeId);
    return [
      button(
        fill(chosen ? copy.unselectNode : copy.selectNode, { id: nodeId }),
        () => change(toggled(value, nodeId, !chosen), focus),
        chosen ? "secondary" : "secondary is-add",
      ),
    ];
  }
  return [];
}

/** グラフの上で目立たせるアドレス。値は読み上げに使う説明。 */
export function graphMarks(part, value, graphId, { copy, lang }) {
  if (part.type === "trail" && part.view === graphId)
    return [
      [part.start, copy.trailStart],
      ...value.map((hop, index) => [hop.node, fill(copy.trailHop, { number: index + 1 })]),
    ];
  if (part.type === "select" && part.compact) return value.map((id) => [id, part.label[lang]]);
  return [];
}
