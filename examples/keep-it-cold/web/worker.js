import { fresh, TICK_MS } from "./engine.js";
import { acceptsInGame } from "./lab-workflow.js";
import { advanceGame } from "./player.js";

let state = fresh();
function change(action) {
  if (!acceptsInGame(action)) return;
  const next = advanceGame(state, action);
  if (next !== state) {
    state = next;
    postMessage(state);
  }
}
self.onmessage = (event) => change(event.data);
setInterval(() => change("tick"), TICK_MS);
