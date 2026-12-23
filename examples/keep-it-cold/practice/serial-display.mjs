// The boot script prints one marker per startup step for the page to wait on.
// They are not output of anything the player runs, so no transcript shows them.
const startupMarker = /(?<=^|\n)(?:\r?\n)?PRACTICE_[A-Z_]*(?:\r?\n|\r?$)/g;
export const withoutStartupMarkers = (text) => text.replace(startupMarker, "");

// A bounded terminal view: decode real guest serial bytes as UTF-8, not Latin-1.
export function attachSerialDisplay(vm, display, queue = requestAnimationFrame) {
  const decoder = new TextDecoder();
  const input = new Uint8Array(1);
  let pending = false;
  let active = true;
  let text = "";
  const show = () => {
    display.value = withoutStartupMarkers(text);
    display.scrollTop = display.scrollHeight;
  };
  function push(byte) {
    input[0] = byte;
    text = (text + decoder.decode(input, { stream: true })).slice(-24000);
    if (pending) return;
    pending = true;
    queue(() => {
      pending = false;
      if (active) show();
    });
  }
  vm.add_listener("serial0-output-byte", push);
  return {
    stop() {
      if (active) {
        active = false;
        vm.remove_listener("serial0-output-byte", push);
        show();
      }
      return withoutStartupMarkers(text);
    },
    clear() {
      text = "";
      display.value = "";
    },
  };
}

// The prompt, line editing and commands belong to the local guest's serial TTY.
// There is no separate command editor, parser, or forwarding to a host shell.
export function mountSerialTerminal(
  document, vm, startup, Terminal, FitAddon, say = (ja) => ja, startupText = "",
) {
  const host = document.createElement("div");
  host.id = "practiceTerminalScreen";
  host.className = "practice-tty";
  host.setAttribute("aria-label", say("演習用 Linux ターミナル", "Practice Linux terminal"));
  const screen = document.createElement("div");
  screen.className = "practice-tty-screen";
  host.append(screen);
  startup.before(host);
  const terminal = new Terminal({
    cursorBlink: true,
    fontSize: 16,
    scrollback: 1500,
    theme: { background: "#07121b", foreground: "#d8ebf2", cursor: "#d8ebf2" },
  });
  const fit = new FitAddon();
  terminal.loadAddon(fit);
  terminal.open(screen);
  const resize = new ResizeObserver(() => {
    if (screen.clientWidth && screen.clientHeight) fit.fit();
  });
  resize.observe(screen);
  const focus = () => terminal.focus();
  host.addEventListener("pointerup", focus);
  const encoder = new TextEncoder();
  const keyboard = terminal.onData((value) => {
    const bytes = encoder.encode(value);
    for (let offset = 0; offset < bytes.length; offset += 1024) {
      vm.serial0_send(String.fromCharCode(...bytes.subarray(offset, offset + 1024)));
    }
  });
  const chunks = [];
  let frame = null;
  const output = (byte) => {
    chunks.push(byte);
    if (frame !== null) return;
    frame = requestAnimationFrame(() => {
      frame = null;
      terminal.write(Uint8Array.from(chunks.splice(0)));
    });
  };
  vm.add_listener("serial0-output-byte", output);
  if (startupText) terminal.write(new TextEncoder().encode(startupText));
  vm.serial0_send("\n"); // Ask the actual guest shell to print a fresh prompt.
  return {
    focus,
    stop() {
      if (frame !== null) cancelAnimationFrame(frame);
      vm.remove_listener("serial0-output-byte", output);
      keyboard.dispose();
      resize.disconnect();
      terminal.dispose();
      host.remove();
    },
  };
}
