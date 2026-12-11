// A bounded terminal view: decode real guest serial bytes as UTF-8, not Latin-1.
export function attachSerialDisplay(vm, display, queue = requestAnimationFrame) {
  const decoder = new TextDecoder();
  const input = new Uint8Array(1);
  let pending = false;
  let active = true;
  let text = "";
  let displayed = false;
  function push(byte) {
    input[0] = byte;
    text = (text + decoder.decode(input, { stream: true })).slice(-24000);
    if (pending) return;
    pending = true;
    queue(() => {
      pending = false;
      if (!active) return;
      const previousTop = display.scrollTop;
      const follow = !displayed || display.scrollHeight - display.clientHeight - previousTop <= 4;
      // Keep an interactive prompt below the transcript rather than duplicating it.
      display.value = text.replace(/(?:^|\r?\n)~% $/u, "");
      display.scrollTop = follow ? display.scrollHeight : previousTop;
      displayed = true;
    });
  }
  vm.add_listener("serial0-output-byte", push);
  return {
    stop() {
      active = false;
      vm.remove_listener("serial0-output-byte", push);
    },
    clear() {
      text = "";
      display.value = "";
      displayed = false;
    },
  };
}
