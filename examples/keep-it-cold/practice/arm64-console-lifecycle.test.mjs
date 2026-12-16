import assert from "node:assert/strict";
import test from "node:test";
import { createArm64ConsoleLauncher } from "./arm64-console-lifecycle.mjs";
import { matchesConsoleFrameURL } from "./arm64-console-frame.mjs";

test("the console frame accepts only the packaged URL or its exact Pages alias", () => {
  const packaged = new URL("https://example.test/keep-it-cold/practice/version/arm64-console.html");
  const pagesAlias = packaged.href.slice(0, -5);
  assert.equal(matchesConsoleFrameURL(packaged.href, packaged), true);
  assert.equal(matchesConsoleFrameURL(pagesAlias, packaged), true);
  for (const redirected of [
    pagesAlias.replace("example.test", "other.test"),
    pagesAlias.replace("/version/", "/other/"),
    pagesAlias + "?next=elsewhere",
    pagesAlias + "#other",
    "about:blank",
  ]) {
    assert.equal(matchesConsoleFrameURL(redirected, packaged), false, redirected);
  }
});

function fixture(override = {}) {
  const history = [];
  const sessions = [];
  const frames = [];
  const launcher = createArm64ConsoleLauncher({
    async openParticipantSession() {
      const session = {
        open: async () => { history.push("login"); return true; },
        close: async () => { history.push("close connection"); },
      };
      sessions.push(session);
      return session;
    },
    async mountFrame(callbacks) {
      frames.push(callbacks);
      return {
        focus() { history.push("focus"); },
        remove() { history.push("remove frame"); },
      };
    },
    notify: (state) => history.push(state),
    ...override,
  });
  return { history, sessions, frames, launcher };
}

test("concurrent opens use one connection; opening again focuses the same native frame", async () => {
  const { launcher, history, sessions, frames } = fixture();
  const first = launcher.open();
  assert.equal(launcher.open(), first);
  assert.equal(await first, true);
  assert.equal(await launcher.open(), true);
  assert.equal(sessions.length, 1);
  assert.equal(frames.length, 1);
  await launcher.close();
  assert.deepEqual(history, ["opening", "login", "focus", "opened", "focus", "remove frame", "close connection"]);
});

test("stock logout retires the view; the next open starts a fresh connection", async () => {
  const { launcher, history, sessions, frames } = fixture();
  await launcher.open();
  frames[0].onSignedOut();
  await launcher.open();
  assert.equal(sessions.length, 2);
  assert.deepEqual(history.slice(4), ["signed-out", "remove frame", "close connection", "opening", "login", "focus", "opened"]);
  await launcher.close();
});

test("frame load failure closes the participant connection and does not lock out a retry", async () => {
  let calls = 0;
  const { launcher, history, sessions } = fixture({
    async mountFrame() {
      if (++calls === 1) throw new Error("missing package");
      return { remove: () => undefined };
    },
  });
  await assert.rejects(launcher.open(), /missing package/);
  assert.equal(await launcher.open(), true);
  assert.equal(sessions.length, 2);
  assert.deepEqual(history.slice(0, 4), ["opening", "login", "close connection", "unavailable"]);
  await launcher.close();
});

test("an aborted game removes even a late frame and discards its participant connection", async () => {
  const abort = new AbortController();
  let finishFrame, entered;
  const enteredFrame = new Promise((resolve) => { entered = resolve; });
  let removed = false;
  const { launcher, history } = fixture({
    signal: abort.signal,
    mountFrame: () => new Promise((resolve) => { finishFrame = resolve; entered(); }),
  });
  const opening = launcher.open();
  await enteredFrame;
  abort.abort();
  finishFrame({ remove() { removed = true; } });
  await assert.rejects(opening, { name: "AbortError" });
  await launcher.close();
  assert.equal(removed, true);
  assert.deepEqual(history, ["opening", "login", "close connection"]);
});
