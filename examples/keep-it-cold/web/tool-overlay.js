// Move the existing pane rather than booting another VM or remounting the console.
export function mountToolOverlay(dialog, view = globalThis) {
  const content = dialog.querySelector("[data-tool-content]");
  const title = dialog.querySelector("[data-tool-title]");
  const exit = dialog.querySelector("[data-tool-exit]");
  const viewport = view.visualViewport;
  let active;
  const refresh = () => {
    if (!dialog.open || !viewport) return;
    for (const [key, size] of Object.entries({
      width: viewport.width,
      height: viewport.height,
      left: viewport.offsetLeft,
      top: viewport.offsetTop,
    })) {
      if (Number.isFinite(size)) dialog.style.setProperty(`--tool-${key}`, `${size}px`);
    }
  };
  function restore() {
    if (!active) return;
    const { marker, panel, trigger } = active;
    active = undefined;
    marker.replaceWith(panel);
    trigger.setAttribute("aria-expanded", "false");
    delete dialog.dataset.tool;
    for (const event of ["resize", "scroll"]) viewport?.removeEventListener(event, refresh);
    if (trigger.getClientRects().length) trigger.focus({ preventScroll: true });
  }
  function close() {
    if (dialog.open) dialog.close();
    restore();
  }
  exit.addEventListener("click", close);
  dialog.addEventListener("close", restore);
  dialog.addEventListener("cancel", (event) => {
    // Escape belongs to editors and shells when their input has focus.
    if (
      dialog.dataset.tool === "terminal" &&
      dialog.ownerDocument.activeElement?.matches(".xterm textarea")
    )
      event.preventDefault();
  });
  return {
    close,
    bind(trigger, panel, name, label) {
      trigger.hidden = false;
      trigger.addEventListener("click", () => {
        if (dialog.open || panel.hidden || panel.querySelector("iframe")) return;
        const marker = dialog.ownerDocument.createComment("expanded tool");
        panel.before(marker);
        active = { marker, panel, trigger };
        dialog.dataset.tool = name;
        title.textContent = label;
        content.append(panel);
        trigger.setAttribute("aria-expanded", "true");
        try {
          dialog.showModal();
        } catch (error) {
          restore();
          throw error;
        }
        refresh();
        for (const event of ["resize", "scroll"]) viewport?.addEventListener(event, refresh);
        exit.focus({ preventScroll: true });
      });
    },
  };
}
