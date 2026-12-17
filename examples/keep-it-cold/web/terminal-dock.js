// Keep the guest and its scrollback mounted while the bottom dock opens and closes.
export function mountTerminalDock({ panel, trigger, dismiss, focusTerminal, view = globalThis }) {
  const viewport = view.visualViewport;
  let available = false;
  let open = false;

  function position() {
    if (!open || !viewport) return;
    panel.style.setProperty("--terminal-viewport", `${viewport.height}px`);
    panel.style.setProperty(
      "--terminal-bottom",
      `${Math.max(0, view.innerHeight - viewport.height - viewport.offsetTop)}px`,
    );
  }

  function show(focus = false) {
    if (!available) return;
    if (!open) {
      open = true;
      panel.hidden = false;
      trigger.setAttribute("aria-expanded", "true");
      for (const event of ["resize", "scroll"]) viewport?.addEventListener(event, position);
      position();
    }
    if (focus) focusTerminal();
  }

  function close(restoreFocus = false) {
    if (!open) return;
    open = false;
    trigger.setAttribute("aria-expanded", "false");
    if (restoreFocus) trigger.focus({ preventScroll: true });
    panel.hidden = true;
    for (const event of ["resize", "scroll"]) viewport?.removeEventListener(event, position);
  }

  trigger.addEventListener("pointerenter", (event) => {
    if (event.pointerType === "mouse" && view.matchMedia("(any-hover: hover)").matches) show();
  });
  trigger.addEventListener("click", () => show(true));
  dismiss.addEventListener("click", () => close(true));

  return {
    show,
    setAvailable(value) {
      if (available === value) return;
      available = value;
      trigger.hidden = !available;
      if (!available) close();
    },
  };
}
