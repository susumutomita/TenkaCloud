// What a page shows until its module runs, and when the module does not come. No text of the
// module is there by then, so the few words stand here.
const WORDS = {
  ja: {
    on: "画面を準備しています…",
    off: "画面を読み込めませんでした。",
    again: "もう一度読み込む",
  },
  en: { on: "Getting the page ready…", off: "The page could not be loaded.", again: "Try again" },
};

/** Runs `load`, which starts the module. `kept` is where the module keeps the chosen language. */
export function begin(load, kept) {
  let language;
  try {
    language = localStorage.getItem(kept);
  } catch {
    // The browser keeps nothing for this page.
  }
  language = (language ?? navigator.language).startsWith("ja") ? "ja" : "en";
  const words = WORDS[language];
  const waiting = document.getElementById("starting");
  document.documentElement.lang = language;
  waiting.lastElementChild.textContent = words.on;
  load().catch((failure) => {
    console.error(failure);
    waiting.className = "failed";
    waiting.lastElementChild.textContent = words.off;
    const again = document.createElement("button");
    again.type = "button";
    again.textContent = words.again;
    again.addEventListener("click", () => location.reload());
    waiting.append(again);
  });
}
