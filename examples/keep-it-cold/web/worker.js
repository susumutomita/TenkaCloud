import { fresh, TICK_MS } from "./engine.js";
import { acceptsInGame } from "./lab-workflow.js";
import { advanceGame } from "./player.js";
import { applyIncidentPause } from "./visible-incident.js";

let state = fresh();
function change(action) {
  if (action !== "dismiss-incident" && !acceptsInGame(action)) return;
  const next = applyIncidentPause(state, action, advanceGame);
  if (next !== state) {
    state = next;
    postMessage(state);
  }
}
self.onmessage = (event) => change(event.data);
setInterval(() => change("tick"), TICK_MS);
