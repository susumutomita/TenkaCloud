// Shows the page of a problem in a frame, and runs the problem on a thread of its own.

// What the page finds in place of its server and of its storage. The frame has no origin, so it
// reaches neither those of the site around it nor any other.
function surroundings(language) {
  if (language) Object.defineProperty(navigator, "language", { value: language });
  const waiting = new Map();
  let last = 0;
  addEventListener("message", ({ source, data }) => {
    if (source !== parent) return;
    const { resolve, reject } = waiting.get(data.id);
    waiting.delete(data.id);
    if (data.error) return reject(new TypeError(data.error));
    const { status, type, text } = data.value;
    resolve(new Response(text, { status, headers: { "content-type": type } }));
  });
  window.fetch = async (_, { method = "GET", headers, body = "" } = {}) => {
    last += 1;
    const id = last;
    const kind = new Headers(headers).get("content-type") ?? undefined;
    parent.postMessage({ id, method, kind, body }, "*");
    return new Promise((resolve, reject) => waiting.set(id, { resolve, reject }));
  };
  const kept = new Map();
  const storage = {
    getItem: (key) => kept.get(String(key)) ?? null,
    setItem: (key, value) => kept.set(String(key), String(value)),
    removeItem: (key) => kept.delete(String(key)),
    clear: () => kept.clear(),
  };
  for (const name of ["localStorage", "sessionStorage"])
    Object.defineProperty(window, name, { value: storage });
  // The frame is as tall as the page, so that nobody scrolls inside of it.
  new ResizeObserver(([{ target }]) => {
    parent.postMessage({ height: target.getBoundingClientRect().height }, "*");
  }).observe(document.documentElement);
}

// A page that fills its window would otherwise never get shorter with its frame.
const FREE = "<style>html, body { height: auto !important; min-height: 0 !important }</style>";

// Longer than any function may take. One that goes on can only be ended with its thread.
const PATIENCE_MS = 60_000;

/**
 * Deploys the problem with these files and shows its page in `frame`. The page is told that the
 * visitor speaks `language`, and `onAnswer` hears how many milliseconds the problem took to answer.
 */
export async function play(frame, { metadata, template, language, onAnswer }) {
  const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  const waiting = new Map();
  let last = 0;
  let ended;
  const end = (reason) => {
    ended ??= new Error(reason);
    worker.terminate();
    for (const { reject, timer } of waiting.values()) {
      clearTimeout(timer);
      reject(ended);
    }
    waiting.clear();
  };
  const call = (act, given) =>
    new Promise((resolve, reject) => {
      if (ended) throw ended;
      last += 1;
      const timer = setTimeout(end, PATIENCE_MS, "The problem does not answer.");
      waiting.set(last, { resolve, reject, timer });
      worker.postMessage({ id: last, act, ...given });
    });
  worker.addEventListener("message", ({ data: { id, value, error } }) => {
    const { resolve, reject, timer } = waiting.get(id);
    clearTimeout(timer);
    waiting.delete(id);
    if (error === undefined) resolve(value);
    else reject(new Error(error));
  });
  // The thread itself did not start.
  worker.addEventListener("error", ({ message }) => end(message || "No thread started."));
  const relay = async ({ source, data }) => {
    if (source !== frame.contentWindow) return;
    if (data.height) {
      frame.style.height = `${Math.ceil(data.height)}px`;
      return;
    }
    const { id, method, kind, body } = data;
    const began = performance.now();
    const answer = await call("ask", { method, kind, body }).then(
      (value) => ({ id, value }),
      (error) => ({ id, error: error.message }),
    );
    onAnswer?.(performance.now() - began);
    // It has no origin that could be named.
    frame.contentWindow?.postMessage(answer, "*");
  };
  const close = () => {
    removeEventListener("message", relay);
    end("The problem was closed.");
  };
  try {
    await call("open", { metadata, template });
    const page = await call("ask", { method: "GET", body: "" });
    if (page.status !== 200) throw new Error(`The page answered ${page.status}.`);
    addEventListener("message", relay);
    frame.sandbox = "allow-scripts";
    frame.allow = "clipboard-write *";
    // Before the first script of the page, and after its doctype.
    const [start] = /^\s*<!doctype[^>]*>/iu.exec(page.text) ?? [""];
    const own = `<script>(${surroundings})(${JSON.stringify(language)})</script>${FREE}`;
    frame.srcdoc = `${start}${own}${page.text.slice(start.length)}`;
  } catch (error) {
    close();
    throw error;
  }
  return { solvedBy: (submission) => call("solvedBy", { submission }), close };
}
