import assert from "node:assert/strict";
import test from "node:test";
import { bindArm64ConsoleSession, watchArm64ConsoleSession } from "./arm64-console-session.mjs";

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
        const packet = value.action === "log-app"
          ? { ok: true, logs: { events: [{ timestamp: 123, message: "A reading was received." }] } }
          : { ok: false };
        reply.enqueue(new TextEncoder().encode(JSON.stringify(packet) + "\n"));
      },
    }),
  };
  const session = bindArm64ConsoleSession(process);
  await assert.rejects(session.readLogs("delete-log-group"), /Unknown console log read/);
  assert.deepEqual(await session.readLogs("log-app"), { events: [{ timestamp: 123, message: "A reading was received." }] });
  await assert.rejects(session.readLogs("log-trail"), /Unknown console log read/);
  assert.equal(await session.readLogs("log-streams"), null);
  assert.deepEqual(actions, ["log-app", "log-streams"]);
  await session.close();
});

test("the game hears what was read or saved, not what was refused or only opened", async () => {
  const heard = [];
  let status = 200;
  const answer = async () => ({ status });
  const session = watchArm64ConsoleSession(
    { readLogs: async (kind) => kind === "log-app" && status === 200 ? { events: [] } : null, trail: answer, storage: answer, iam: answer, status: () => true },
    (activity) => heard.push(activity),
  );
  const incidentKey = "iam-deactivate:SIMK0123456789ABCDEF";
  const everything = async () => {
    for (const kind of ["log-groups", "log-app"]) await session.readLogs(kind);
    await session.trail({ key: "", value: "", token: "" });
    for (const action of ["storage-block-read", "storage-block-enable"]) await session.storage(action);
    for (const action of ["iam-keys", incidentKey]) await session.iam(action);
  };
  await everything();
  assert.deepEqual(heard, ["logs-read", "trail-read", "storage-saved", "key-saved"]);
  status = 403;
  await everything();
  assert.equal(heard.length, 4);
  assert.equal(session.status(), true);
});
