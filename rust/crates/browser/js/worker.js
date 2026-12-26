// The thread on which a problem runs, so that the page around it never waits.
import load, { open } from "./exercise.js";

let opened;
const acts = {
  async open({ metadata, template }) {
    await load({ module_or_path: new URL("./exercise_bg.wasm", import.meta.url) });
    opened = await open(metadata, template);
  },
  async ask({ method, query, kind, body }) {
    const answer = await opened.ask(method, query, kind, body);
    const { status, kind: type, body: text } = answer;
    answer.free();
    return { status, type, text };
  },
  solvedBy: ({ submission }) => opened.solvedBy(submission),
};

self.addEventListener("message", async ({ data: { id, act, ...given } }) => {
  try {
    self.postMessage({ id, value: await acts[act](given) });
  } catch (error) {
    self.postMessage({ id, error: error.message });
  }
});
