// 画面の部品を作る。渡された文字は常に文字として置き、HTML としては解釈しない。
export function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

export function button(label, action, className) {
  const node = element("button", label, className);
  node.type = "button";
  node.addEventListener("click", action);
  return node;
}

export function link(label, href, className) {
  const node = element("a", label, className);
  node.href = href;
  return node;
}

export function externalLink(label, href, className) {
  const node = link(label, href, className);
  node.target = "_blank";
  node.rel = "noopener noreferrer";
  return node;
}

export function box(className, ...children) {
  const node = element("div", undefined, className);
  node.append(...children);
  return node;
}

export function paragraphs(texts, className) {
  return texts.map((text) => element("p", text, className));
}

export function svg(tag, attributes = {}, text) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, String(value));
  if (text !== undefined) node.textContent = text;
  return node;
}

export function sourceList(sources, label) {
  const list = element("ul", undefined, "sources");
  list.setAttribute("aria-label", label);
  for (const source of sources) {
    const item = element("li");
    item.append(externalLink(`${source.publisher}: ${source.title}`, source.url));
    list.append(item);
  }
  return list;
}
