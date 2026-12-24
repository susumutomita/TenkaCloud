import { box, button, element, sourceList } from "./dom.js?v=0d74c17a86";

/**
 * 狭い画面では CSS が行をカードに組み替える。display を変えると表としての意味が
 * 読み上げから消えるので、role を明示して残す。
 */
export function dataTable(headings, rows, caption) {
  const table = element("table", undefined, "data-table");
  table.setAttribute("role", "table");
  table.append(element("caption", caption, "sr-only"));
  const head = element("thead");
  head.setAttribute("role", "rowgroup");
  const headRow = element("tr");
  headRow.setAttribute("role", "row");
  for (const heading of headings) {
    const cell = element("th", heading);
    cell.scope = "col";
    cell.setAttribute("role", "columnheader");
    headRow.append(cell);
  }
  head.append(headRow);
  const body = element("tbody");
  body.setAttribute("role", "rowgroup");
  for (const row of rows) {
    const line = element("tr", undefined, row.note ? "note-row" : "");
    line.setAttribute("role", "row");
    if (row.note) {
      const cell = element("td", row.note);
      cell.colSpan = headings.length;
      cell.setAttribute("role", "cell");
      line.append(cell);
    } else {
      row.cells.forEach((text, index) => {
        const cell = element("td");
        cell.setAttribute("role", "cell");
        cell.dataset.label = headings[index];
        cell.append(element("span", text));
        line.append(cell);
      });
    }
    body.append(line);
  }
  table.append(head, body);
  return table;
}

function tableView(view, { lang }) {
  return dataTable(
    view.columns.map((column) => column[lang]),
    view.rows.map((row) =>
      row.note ? { note: row.note[lang] } : { cells: row.cells.map((cell) => cell[lang]) },
    ),
    view.title[lang],
  );
}

const TOKENS =
  /(\/\/.*$)|\b(contract|function|event|emit|require|external|internal|mapping|onlyRelayer)\b|\b(address|uint256|bool)\b/g;

function codeLine(text) {
  const line = element("span", undefined, "code-line");
  let last = 0;
  for (const match of text.matchAll(TOKENS)) {
    line.append(text.slice(last, match.index));
    const kind = match[1] ? "code-comment" : match[2] ? "code-keyword" : "code-type";
    line.append(element("span", match[0], kind));
    last = match.index + match[0].length;
  }
  line.append(`${text.slice(last)}\n`);
  return line;
}

/** 関数の始まりから、同じ字下げの閉じかっこまで。 */
function functionBlocks(lines) {
  return lines.flatMap((line, start) => {
    const match = line.match(/^(\s*)function (\w+)/);
    if (!match) return [];
    const length = lines.slice(start).indexOf(`${match[1]}}`);
    return [{ name: match[2], start, end: start + length }];
  });
}

function codeView(view, { copy }) {
  const lines = view.code.split("\n");
  const pre = element("pre", undefined, "code");
  const code = element("code");
  const nodes = lines.map(codeLine);
  code.append(...nodes);
  pre.append(code);
  const jumps = box("code-jumps", element("span", copy.jump, "quiet"));
  for (const block of functionBlocks(lines))
    jumps.append(
      button(
        block.name,
        () => {
          nodes.forEach((node, index) => {
            node.classList.toggle("is-picked", index >= block.start && index <= block.end);
          });
          nodes[block.start].scrollIntoView({ block: "center" });
        },
        "code-jump",
      ),
    );
  return box("code-view", jumps, pre);
}

function cardsView(view, { lang, copy }) {
  const list = box("cards");
  for (const card of view.cards) {
    const item = element("article", undefined, "card");
    item.append(element("h4", card.title[lang]), element("p", card.text[lang]));
    if (card.sources) item.append(sourceList(card.sources, copy.sources));
    list.append(item);
  }
  return list;
}

function termsView(view, { lang }) {
  const list = element("dl", undefined, "terms");
  for (const { term, text } of view.terms)
    list.append(box("", element("dt", term[lang]), element("dd", text[lang])));
  return list;
}

export const EVIDENCE_VIEWS = {
  table: tableView,
  code: codeView,
  cards: cardsView,
  terms: termsView,
};
