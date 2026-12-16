import { wireArm64Terminal } from "./arm64-practice-runtime.mjs";

// Match the existing tool panel; the data path is the ARM64 guest's POSIX PTY.
export async function mountArm64Terminal(document, guest, startup, {
  Terminal, FitAddon, Observer = ResizeObserver, say = (ja) => ja,
  onError = () => undefined, signal,
}) {
  signal?.throwIfAborted();
  const host = document.createElement("div");
  host.id = "practiceTerminalScreen";
  host.className = "practice-tty";
  host.setAttribute("aria-label", say("演習用 Linux ターミナル", "Practice Linux terminal"));
  const screen = document.createElement("div");
  screen.className = "practice-tty-screen";
  host.append(screen);

  const terminal = new Terminal({
    cursorBlink: true,
    fontSize: 16,
    scrollback: 1500,
    theme: { background: "#07121b", foreground: "#d8ebf2", cursor: "#d8ebf2" },
  });
  let fit, resize, wire, pty, stopped;
  const focus = () => terminal.focus();
  const fitNow = () => {
    if (screen.clientWidth && screen.clientHeight) fit.fit();
  };
  const abort = () => { void stop().catch(onError); };
  function stop() {
    if (!stopped) {
      signal?.removeEventListener("abort", abort);
      resize?.disconnect();
      host.removeEventListener("pointerup", focus);
      terminal.dispose();
      host.remove();
      stopped = Promise.resolve().then(() => wire ? wire.close() : pty?.close());
    }
    return stopped;
  }
  try {
    startup.before(host);
    fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(screen);
    fitNow();
    pty = await guest.terminal({ cols: terminal.cols, rows: terminal.rows, cwd: "/tmp/fridge" });
    signal?.throwIfAborted();
    wire = wireArm64Terminal(terminal, pty, { onError });
    resize = new Observer(fitNow);
    resize.observe(screen);
    // Apply any layout change during PTY allocation to the new guest.
    fitNow();
    host.addEventListener("pointerup", focus);
    signal?.addEventListener("abort", abort, { once: true });
    return { focus, stop };
  } catch (error) {
    await stop().catch(onError);
    throw error;
  }
}
