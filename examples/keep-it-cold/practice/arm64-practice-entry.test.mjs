import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { createArm64PracticeEntry } from "./arm64-practice-entry.mjs";

const pin = (data) => createHash("sha256").update(data).digest("hex");
globalThis.location = new URL("https://example.test/keep-it-cold/");
const doc = { documentElement: { lang: "en" } };
const empty = () => undefined;

function packageFixture() {
  const bytes = Buffer.from("fixture asset");
  const h = pin(bytes);
  const files = Object.fromEntries(
    ["simulator", "guest-seed", "console-op", "starter-controller.py",
      "zip-arm64", "arm64-provision-repair-profile.sh", "arm64-practice-aws-config"]
      .map(name => [name, { bytes: bytes.length, sha256: h, parts: [h] }]),
  );
  const manifest = Buffer.from(JSON.stringify({ format: 2, files }));
  return {
    manifestURL: "/practice/arm64-assets.json",
    manifestPin: { bytes: manifest.length, sha256: pin(manifest) },
    fetchAsset: async (url) => new Response(url.pathname.endsWith(".json") ? manifest : bytes),
    mountParticipantConsole: empty,
  };
}

test("ordinary entry checks pack bytes before composing and closes the previous attempt", async () => {
  const signals = [];
  const stopped = [];
  const start = createArm64PracticeEntry({
    ...packageFixture(),
    async compose(document, onVerify, onProgress, options) {
      assert.equal(document, doc);
      assert.equal(onVerify, empty);
      assert.equal(typeof options.runHandler, "function");
      options.onActivity("trail-read");
      assert.equal(new TextDecoder().decode(options.files.simulator), "fixture asset");
      signals.push(options.signal);
      return { async stop() { stopped.push(options.signal); } };
    },
  });
  const heard = [];
  const first = await start(doc, empty, empty, (activity) => heard.push(activity));
  assert.deepEqual(heard, ["trail-read"]);
  const stop = first.stop();
  assert.equal(first.stop(), stop);
  await stop;
  const second = await start(doc, empty);
  assert.equal(signals[0].aborted, true);
  assert.equal(signals[1].aborted, false);
  await second.stop();
  assert.equal(stopped.length, 2);
});

test("a bad manifest does not start a guest or hand over an empty runtime", async () => {
  const fixture = packageFixture();
  const start = createArm64PracticeEntry({
    ...fixture,
    manifestPin: { ...fixture.manifestPin, sha256: "0".repeat(64) },
    compose: () => assert.fail("An invalid pack reached the guest"),
  });
  await assert.rejects(start(doc, empty), /integrity/);
});
