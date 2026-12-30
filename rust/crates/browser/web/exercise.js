// Installed before any scripts from the catalog. This frame has an opaque origin.
function connect(language) {
  const values = new Map();
  Object.defineProperty(window, "localStorage", {
    value: {
      getItem: (key) => values.get(String(key)) ?? null,
      setItem: (key, value) => values.set(String(key), String(value)),
      removeItem: (key) => values.delete(String(key)),
      clear: () => values.clear(),
      key: (index) => [...values.keys()][index] ?? null,
      get length() {
        return values.size;
      },
    },
  });
  Object.defineProperty(navigator, "language", { value: language });
  window.fetch = async (address, options) => {
    if (address !== location.href || options?.method !== "POST" || typeof options.body !== "string")
      throw new TypeError("Only a POST to this page is available.");
    const { port1, port2 } = new MessageChannel();
    const reply = new Promise((resolve, reject) => {
      port1.onmessage = ({ data }) => {
        port1.close();
        if (data.error) reject(new Error(data.error));
        else
          resolve(
            new Response(data.text, {
              status: data.status,
              headers: { "Content-Type": "application/json" },
            }),
          );
      };
    });
    parent.postMessage({ body: options.body }, "*", [port2]);
    return reply;
  };
}

// Keep a separate frame, state and fixed destination for each stage. A message cannot name a URL,
// supply headers, or ask the host to act as the organizer or a participant.
export function exercise(frame, answer, language, status) {
  // Let the exercise confirm a restart and copy a result without granting origin access.
  frame.setAttribute("sandbox", "allow-scripts allow-modals");
  frame.allow = "clipboard-write";
  frame.referrerPolicy = "no-referrer";
  let current;
  let generation = 0;
  window.addEventListener("message", async ({ source, origin, data, ports }) => {
    if (source !== frame.contentWindow || origin !== "null" || !current || !ports[0]) return;
    const port = ports[0];
    try {
      if (typeof data?.body !== "string" || new TextEncoder().encode(data.body).length > 65536)
        throw new Error("Invalid request body.");
      const { text, status } = await answer({
        screen: "exercise",
        target: current,
        method: "POST",
        body: data.body,
      });
      port.postMessage({ text, status });
    } catch (error) {
      port.postMessage({ error: error.message });
    } finally {
      port.close();
    }
  });
  return async (target) => {
    if (target === current) return;
    const opening = ++generation;
    current = undefined;
    frame.removeAttribute("srcdoc");
    status("preparing");
    try {
      const page = await answer({ screen: "exercise", target });
      if (opening !== generation) return;
      if (page.status !== 200 || !page.headers.includes("text/html; charset=utf-8"))
        throw new Error(`HTTP ${page.status}`);
      const policy =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'";
      const bridge = `<meta http-equiv="Content-Security-Policy" content="${policy}"><script>(${connect.toString()})(${JSON.stringify(language())})</script>`;
      current = target;
      frame.srcdoc = `<!doctype html>${bridge}${page.text}`;
      status();
    } catch (error) {
      if (opening === generation) status("failed", error.message);
    }
  };
}
