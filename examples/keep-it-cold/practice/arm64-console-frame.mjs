import { createArm64ConsoleLauncher } from "./arm64-console-lifecycle.mjs";

const frameURL = new URL("arm64-console.html", import.meta.url);

// Pages serves .html files at their exact extensionless URL; generic
// static servers can serve the original URL. Trust no other navigation.
export function matchesConsoleFrameURL(actual, expected) {
  const canonical = new URL(expected);
  canonical.pathname = canonical.pathname.replace(/\.html$/, "");
  return actual === expected.href || actual === canonical.href;
}

// This is a trusted, packaged same-origin frame: separate DOM, CSS and
// navigation, not a sandbox for untrusted scripts. It receives no credentials.
export function mountParticipantConsole({ target, signal, openParticipantSession }) {
  const doc = target.ownerDocument;
  const ja = doc.documentElement.lang === "ja";
  const say = (jp, en) => ja ? jp : en;
  const status = doc.createElement("p");
  status.setAttribute("role", "status");
  status.hidden = true;
  target.append(status);

  const launcher = createArm64ConsoleLauncher({
    openParticipantSession,
    signal,
    lang: ja ? "ja" : "en",
    mountFrame: (callbacks) => loadConsoleFrame(target, frameURL, callbacks, say),
    notify(state) {
      const messages = {
        opening: say("コンソールに接続しています…", "Connecting to the console…"),
        "signed-out": say("サインアウトしました。コンソールを開き直せます。", "Signed out. You can reopen the console."),
        "sign-in-required": say("接続が切れました。コンソールを開き直してください。", "Connection ended. Reopen the console to reconnect."),
        unavailable: say("コンソールを開けませんでした。もう一度お試しください。", "Could not open the console. Please try again."),
      };
      status.textContent = messages[state] ?? "";
      status.hidden = state === "opened";
    },
  });

  return {
    open: () => launcher.open().catch((error) => {
      if (signal?.aborted) throw error;
      return false;
    }),
    async close() {
      try {
        await launcher.close();
      } finally {
        status.remove();
      }
    },
  };
}

function loadConsoleFrame(target, url, { signal, ...callbacks }, say) {
  signal.throwIfAborted();
  const doc = target.ownerDocument;
  const frame = doc.createElement("iframe");
  frame.title = say("クラウドコンソール", "Cloud console");
  frame.className = "practice-console-frame";
  frame.referrerPolicy = "no-referrer";
  frame.src = url.href;
  return new Promise((resolve, reject) => {
    const deadline = setTimeout(() => fail(new Error("Console assets did not load")), 15000);
    function detach() {
      clearTimeout(deadline);
      signal.removeEventListener("abort", abort);
      frame.removeEventListener("load", ready);
      frame.removeEventListener("error", failed);
    }
    function fail(error) {
      detach();
      frame.remove();
      reject(error);
    }
    function abort() { fail(signal.reason); }
    function failed() { fail(new Error("Console assets could not load")); }
    function ready() {
      try {
        signal.throwIfAborted();
        const view = frame.contentWindow;
        if (!view || !matchesConsoleFrameURL(view.location.href, url)
            || typeof view.mountTenkaConsole !== "function") {
          throw new Error("Console frame is missing its verified entrypoint");
        }
        const unmount = view.mountTenkaConsole(callbacks, jaLanguage(doc));
        detach();
        resolve({
          focus: () => frame.focus(),
          remove() {
            try { unmount(); }
            finally { frame.remove(); }
          },
        });
      } catch (error) {
        fail(error);
      }
    }
    signal.addEventListener("abort", abort, { once: true });
    frame.addEventListener("load", ready, { once: true });
    frame.addEventListener("error", failed, { once: true });
    target.append(frame);
  });
}

function jaLanguage(doc) {
  return doc.documentElement.lang === "ja" ? "ja" : "en";
}
