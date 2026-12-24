import assert from "node:assert/strict";
import test from "node:test";
import { bindArm64ConsoleSession } from "./arm64-console-session.mjs";

test("native auth pipe serializes operations and rejects extras without exposing the reply", async () => {
  let replies;
  const packets = [];
  const encoder = new TextEncoder();
  const process = {
    stdout: new ReadableStream({ start(controller) { replies = controller; } }),
    stderr: new ReadableStream(),
    stdin: new WritableStream({
      write(data) {
        const packet = JSON.parse(new TextDecoder().decode(data));
        assert.deepEqual(Object.keys(packet), ["action"]);
        packets.push(packet.action);
        if (packet.action === "sign-out") {
          replies.enqueue(encoder.encode('{"ok":true,"unexpected":1}\n'));
        } else {
          replies.enqueue(encoder.encode('{"ok":'));
          replies.enqueue(encoder.encode('true}\n'));
        }
      },
    }),
  };
  const session = bindArm64ConsoleSession(process);
  assert.deepEqual(await Promise.all([session.open(), session.status()]), [true, true]);
  await assert.rejects(session.signOut(), /Could not verify/);
  await assert.rejects(session.status(), /Console session ended/);
  assert.deepEqual(packets, ["open", "status", "sign-out"]);
  await session.close();
});

test("the participant pipe accepts only named log reads and keeps signed-out replies distinct", async () => {
  let reply;
  const actions = [];
  const process = {
    stdout: new ReadableStream({ start(controller) { reply = controller; } }),
    stderr: new ReadableStream(),
    stdin: new WritableStream({
      write(data) {
        const value = JSON.parse(new TextDecoder().decode(data));
        assert.deepEqual(Object.keys(value), ["action"]);
        actions.push(value.action);
        const packet = value.action === "log-app" || value.action === "log-trail"
          ? { ok: true, logs: { events: [{ timestamp: 123, message: "A reading was received." }] } }
          : { ok: false };
        reply.enqueue(new TextEncoder().encode(JSON.stringify(packet) + "\n"));
      },
    }),
  };
  const session = bindArm64ConsoleSession(process);
  await assert.rejects(session.readLogs("delete-log-group"), /Unknown console log read/);
  assert.deepEqual(await session.readLogs("log-app"), { events: [{ timestamp: 123, message: "A reading was received." }] });
  assert.equal((await session.readLogs("log-trail")).events.length, 1);
  assert.equal(await session.readLogs("log-streams"), null);
  assert.deepEqual(actions, ["log-app", "log-trail", "log-streams"]);
  await session.close();
});
