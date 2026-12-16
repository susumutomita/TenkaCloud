import assert from "node:assert/strict";
import test from "node:test";
import { bootstrapArm64Exercise } from "./arm64-exercise-bootstrap.mjs";

function fake(statuses) {
  const events = [];
  const guest = {
    async startSimulator() { events.push("start"); },
    async consoleBootstrap(path) {
      assert.equal(path, "/_simulator/v1/capabilities");
      events.push("protected-route");
      return new Response(null, { status: statuses.shift() ?? 503 });
    },
    async command(file, args, options) {
      events.push([file, args, options.user]);
      return { exitCode: 0 };
    },
  };
  return { events, guest };
}

test("the fixture starts only after native authentication is available, under a separate OS user", async () => {
  const { events, guest } = fake([503, 401]);
  await bootstrapArm64Exercise(guest, { pause: async () => undefined });
  assert.deepEqual(events.slice(0, 3), ["start", "protected-route", "protected-route"]);
  assert.equal(events[3][2], "root");
  assert.equal(events[3][1].at(-1), "/var/lib/tenka-fridge-logs");
  assert.equal(events[4][2], "root");
  assert.equal(events[5][2], "simhost");
  assert.equal(events[5][1][0], "TENKA_FRIDGE_TOKEN_FILE=/home/simhost/server-token");
});

test("anonymous service availability is not accepted as authentication or a ready exercise", async () => {
  const { events, guest } = fake([200]);
  await assert.rejects(bootstrapArm64Exercise(guest), /unexpectedly accepts anonymous/);
  assert.deepEqual(events, ["start", "protected-route"]);
});
