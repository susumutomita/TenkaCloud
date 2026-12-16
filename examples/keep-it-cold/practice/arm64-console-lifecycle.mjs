import { createArm64ConsoleTransport } from "./arm64-console-transport.mjs";

// A launcher for the stock console; only the frame loader knows about DOM and
// package assets. The guest factory supplies a participant connection, not a shell.
export function createArm64ConsoleLauncher({ openParticipantSession, mountFrame, notify, signal, lang }) {
  const lifetime = new AbortController();
  const launchSignal = signal ? AbortSignal.any([lifetime.signal, signal]) : lifetime.signal;
  let current, pending, closing;
  const check = () => launchSignal.throwIfAborted();

  function dispose(attempt) {
    if (!attempt) return;
    attempt.disposing ??= Promise.resolve().then(async () => {
      try {
        await attempt.removeFrame?.();
      } finally {
        await attempt.transport?.close();
      }
    });
    return attempt.disposing;
  }

  function retirement(attempt, state) {
    return () => {
      if (launchSignal.aborted || attempt.retired) return;
      attempt.retired = true;
      if (current === attempt) dispose(attempt).catch(() => undefined);
      notify(state);
    };
  }

  function open() {
    if (launchSignal.aborted) return Promise.reject(launchSignal.reason);
    if (pending) return pending;
    pending = Promise.resolve().then(async () => {
      if (current && !current.retired) {
        current.focus?.();
        return true;
      }
      const old = current;
      current = undefined;
      await dispose(old);
      check();
      const attempt = { retired: false };
      notify("opening");
      try {
        const session = await openParticipantSession();
        attempt.transport = createArm64ConsoleTransport(session, { signal: launchSignal, lang });
        check();
        if (!(await attempt.transport.open())) throw new Error("Participant session was not opened");
        const frame = await mountFrame({
          signal: launchSignal,
          request: attempt.transport.request,
          onAuthenticationRequired: retirement(attempt, "sign-in-required"),
          onSignedOut: retirement(attempt, "signed-out"),
        });
        attempt.removeFrame = frame.remove;
        attempt.focus = frame.focus;
        check();
        if (attempt.retired) {
          await dispose(attempt);
          return false;
        }
        current = attempt;
        attempt.focus?.();
        notify("opened");
        return true;
      } catch (error) {
        if (current === attempt) current = undefined;
        await dispose(attempt).catch(() => undefined);
        check();
        notify("unavailable");
        throw error;
      }
    }).finally(() => { pending = undefined; });
    return pending;
  }

  function close() {
    if (!closing) {
      launchSignal.removeEventListener("abort", abort);
      closing = Promise.resolve().then(async () => {
        await pending?.catch(() => undefined);
        const old = current;
        current = undefined;
        await dispose(old);
      });
      lifetime.abort();
    }
    return closing;
  }

  const abort = () => { close().catch(() => undefined); };
  launchSignal.addEventListener("abort", abort, { once: true });
  return Object.freeze({ open, close });
}
