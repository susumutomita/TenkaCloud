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
  assert.equal(await session.signIn("invalid"), false);
  assert.deepEqual(await Promise.all([session.signIn("a".repeat(32)), session.status()]), [true, true]);
  await assert.rejects(session.signOut(), /Could not verify/);
  await assert.rejects(session.status(), /Console session ended/);
  assert.deepEqual(packets, ["sign-in", "status", "sign-out"]);
  await session.close();
});
