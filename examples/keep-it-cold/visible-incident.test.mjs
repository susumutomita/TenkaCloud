import assert from "node:assert/strict";
import test from "node:test";
import { fresh } from "./web/engine.js";
import { advanceGame } from "./web/player.js";
import { applyIncidentPause, visibleIncident } from "./web/visible-incident.js";

test("beginner incident distinguishes initial breach, cooling and actual AWS recurrence", () => {
  let state = fresh();
  assert.equal(visibleIncident(state, false), null);
  state = advanceGame(state, "start");
  assert.equal(visibleIncident(state, false), "app");
  assert.equal(visibleIncident(state, true), null);
  state = advanceGame(state, "local-cool");
  assert.equal(visibleIncident(state, false), "cooled");
  state = advanceGame(state, "app-fix");
  assert.equal(visibleIncident(state, false), "app-fixed");
  for (let i = 0; i < 7; i++) state = advanceGame(state, "tick");
  assert.equal(visibleIncident(state, false), "cloud");
  assert.equal(state.target, 70);
  state = advanceGame(state, "bucket-private");
  assert.equal(visibleIncident(state, false), "bucket-closed");
  assert.equal(state.verified, false);
  state = advanceGame(state, "ops-fix");
  state = advanceGame(state, "app-fix");
  assert.equal(visibleIncident(state, false), "cloud-fixed");
  assert.equal(state.verified, false);
});

test("blocked attack is not presented as a successful intrusion", () => {
  const started = advanceGame(fresh(), "start");
  assert.equal(visibleIncident({
    ...started, checkpoints: [{ stage: "automation", blocked: true }],
  }, false), "blocked");
});

test("the alert pauses time and recurrence switches to the true unsafe state", () => {
  const act = (s, action) => applyIncidentPause(s, action, advanceGame);
  let s = act(fresh(), "start");
  assert.equal(s.beginnerNotice.kind, "app");
  assert.equal(act(s, "tick"), s);
  s = act(s, "dismiss-incident");
  s = act(s, "local-cool");
  for (let i = 0; i < 9; i++) s = act(s, "tick");
  assert.equal(s.target, 70);
  assert.equal(visibleIncident(s, false), "app");
  assert.deepEqual(s.beginnerNotice, { kind: "app", time: "EVT-09" });
  assert.equal(act(s, "tick").t, 9);
  s = act(s, "dismiss-incident");
  s = act(s, "local-cool");
  s = act(s, "app-fix");
  for (let i = 0; i < 7; i++) s = act(s, "tick");
  assert.equal(s.beginnerNotice.kind, "cloud");
  assert.equal(visibleIncident(s, false), "cloud");
});
