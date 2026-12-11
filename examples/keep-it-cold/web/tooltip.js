import { placeTip } from "./tooltip-position.js";

const tipTarget = (event) =>
  event.target instanceof Element ? event.target.closest("[data-tip]") : null;

export function mountTooltips(root = document) {
  const tip = document.createElement("div");
  tip.id = "hoverTip";
  tip.className = "hover-tip";
  tip.setAttribute("role", "tooltip");
  tip.hidden = true;
  let anchor = null;
  const hide = () => {
    anchor?.removeAttribute("aria-describedby");
    anchor = null;
    tip.hidden = true;
  };
  const show = (target) => {
    if (!target.dataset.tip) return;
    // A modal dialog sits in the top layer, so the tip must live inside it to be visible.
    (target.closest("dialog") ?? document.body).append(tip);
    anchor?.removeAttribute("aria-describedby");
    anchor = target;
    tip.textContent = target.dataset.tip;
    tip.hidden = false;
    target.setAttribute("aria-describedby", tip.id);
    const size = { width: tip.offsetWidth, height: tip.offsetHeight };
    const viewport = { width: innerWidth, height: innerHeight };
    const position = placeTip(target.getBoundingClientRect(), size, viewport);
    tip.style.left = `${position.left}px`;
    tip.style.top = `${position.top}px`;
    tip.dataset.placement = position.placement;
  };
  root.addEventListener("pointerover", (event) => {
    const target = tipTarget(event);
    if (event.pointerType !== "touch" && target && target !== anchor) show(target);
  });
  root.addEventListener("pointerout", (event) => {
    const target = tipTarget(event);
    if (target && target === anchor && !target.contains(event.relatedTarget)) hide();
  });
  root.addEventListener("focusin", (event) => {
    const target = tipTarget(event);
    if (target?.matches(":focus-visible")) show(target);
  });
  root.addEventListener("focusout", hide);
  root.addEventListener("click", hide);
  addEventListener("scroll", hide, { passive: true, capture: true });
  addEventListener("keydown", (event) => {
    if (event.key === "Escape") hide();
  });
}
