// Runs the exercise server in its own thread. One worker holds one visit; ending the worker
// destroys the records, the rule and the result together.
import { createExerciseServer } from "./exercise-server.js?v=cc8aa84a5b";

let server = null;

self.addEventListener("message", ({ data }) => {
  const { id, op, body } = data;
  try {
    if (op === "start") {
      if (server) throw new Error("already started");
      server = createExerciseServer(body.locale);
      self.postMessage({ id, result: server.handle("state") });
      return;
    }
    if (!server) throw new Error("not started");
    self.postMessage({ id, result: server.handle(op, body) });
  } catch {
    // The page only needs to know that there is no result; it never treats this as a pass.
    self.postMessage({ id, failed: true });
  }
});
