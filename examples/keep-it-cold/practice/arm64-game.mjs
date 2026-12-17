import { bootstrapArm64Exercise } from "./arm64-exercise-bootstrap.mjs";
import { startArm64Guest } from "./arm64-practice-runtime.mjs";
import { prepareArm64Workspace } from "./arm64-practice-workspace.mjs";
import { prepareArm64Readbacks } from "./arm64-readback.mjs";
import { mountArm64Terminal } from "./arm64-terminal-view.mjs";
import { mountPracticeTools } from "./shared-mounts.mjs";

// Shares the ordinary game layout. A build must supply a verified ARM64 pack
// and a participant console bound to the same kernel before exposing this mode.
export async function startArm64Game(document, onVerify, onProgress, {
  createKernel, distro, files, Terminal, FitAddon, mountParticipantConsole, runHandler, prepareParticipantCLI, signal,
}) {
  if (typeof mountParticipantConsole !== "function" || typeof runHandler !== "function") {
    throw new TypeError("This build is missing the participant console or recovery runtime");
  }
  signal?.throwIfAborted();
  const say = (ja, en) => document.documentElement.lang === "en" ? en : ja;
  const cancel = new AbortController();
  const spinner = document.getElementById("practiceStartupSerial");
  if (!spinner) throw new Error("Missing practice startup log");
  const mounts = mountPracticeTools(document, say);
  const landing = mounts.terminal.parentElement;
  spinner.append(mounts.terminal);
  const setup = say("環境を立ち上げています", "Starting the environment");
  let startupLog = "";
  const appendKernel = (output) => {
    startupLog = (startupLog + output).slice(-24000);
    mounts.terminal.value = startupLog;
    mounts.terminal.scrollTop = mounts.terminal.scrollHeight;
  };
  let guest, view, consoleSession, button, status, terminalCSS, closeTask;
  const abort = () => { stop().catch(() => undefined); };
  signal?.addEventListener("abort", abort, { once: true });

  function stop() {
    if (!closeTask) {
      signal?.removeEventListener("abort", abort);
      cancel.abort();
      closeTask = Promise.resolve().then(async () => {
        try {
          await Promise.allSettled([
            Promise.resolve().then(() => view?.stop()),
            Promise.resolve().then(() => consoleSession?.close()),
          ]);
        } finally {
          try {
            await guest?.stop();
          } finally {
            terminalCSS?.remove();
            mounts.recovery.hidden = true;
            button?.remove();
            status?.remove();
            mounts.terminal.remove();
            mounts.consoleRoot.remove();
          }
        }
      });
    }
    return closeTask;
  }

  try {
    onProgress(setup, say("64ビットLinuxを起動しています", "Booting 64-bit Linux"));
    const decoder = new TextDecoder();
    guest = await startArm64Guest({
      createKernel, distro, files, signal: cancel.signal,
      onKernelOutput: (output) => appendKernel(
        typeof output === "string" ? output : decoder.decode(output, { stream: true }),
      ),
    });
    const cwd = await prepareArm64Workspace(guest, cancel.signal);
    onProgress(
      say("シミュレーターを準備しています", "Preparing the simulator"),
      say("演習の初期状態を作っています", "Preparing the initial exercise state"),
    );
    await bootstrapArm64Exercise(guest, { signal: cancel.signal });
    if (prepareParticipantCLI) {
      onProgress(say("ターミナルを準備しています", "Preparing the terminal"),
        say("演習用のAWS CLIを準備しています", "Starting the isolated AWS CLI"));
      await prepareParticipantCLI(guest, cancel.signal);
    }
    const reader = await prepareArm64Readbacks(guest, { signal: cancel.signal });
    if ((await reader.readSetpoint()).Setpoint !== "70") throw new Error("Invalid initial device reading");
    // Supply only the console surface and lifecycle. The participant adapter
    // owns its scoped connection; it is not given the guest command runner.
    const connected = await mountParticipantConsole({
      target: mounts.consoleRoot, signal: cancel.signal, openParticipantSession: guest.openConsoleSession,
    });
    if (cancel.signal.aborted) {
      await connected?.close?.();
      cancel.signal.throwIfAborted();
    }
    consoleSession = connected;
    if (typeof consoleSession?.open !== "function" || typeof consoleSession?.close !== "function") {
      throw new TypeError("The participant console could not initialize");
    }
    terminalCSS = document.createElement("link");
    terminalCSS.rel = "stylesheet";
    terminalCSS.href = new URL("xterm.css", import.meta.url).href;
    await new Promise((resolve, reject) => {
      const done = (callback) => {
        cancel.signal.removeEventListener("abort", onAbort);
        terminalCSS.onload = null;
        terminalCSS.onerror = null;
        callback();
      };
      const onAbort = () => done(() => reject(cancel.signal.reason));
      cancel.signal.addEventListener("abort", onAbort, { once: true });
      terminalCSS.onload = () => done(resolve);
      terminalCSS.onerror = () => done(() => reject(new Error("Practice terminal stylesheet is unavailable")));
      document.head.append(terminalCSS);
    });
    cancel.signal.throwIfAborted();
    landing.append(mounts.terminal);
    view = await mountArm64Terminal(document, guest, mounts.terminal, {
      Terminal, FitAddon, cwd, say, signal: cancel.signal,
    });
    mounts.terminal.remove();
    cancel.signal.throwIfAborted();

    button = document.createElement("button");
    button.id = "verifyPractice";
    button.type = "button";
    button.className = "primary";
    button.textContent = say("復旧を確認", "Verify recovery");
    status = document.createElement("p");
    status.id = "practiceEvidence";
    status.setAttribute("role", "status");
    button.addEventListener("click", async () => {
      button.disabled = true;
      status.textContent = say("復旧を確認中…", "Checking recovery…");
      try {
        await onVerify();
      } finally {
        if (!cancel.signal.aborted) button.disabled = false;
      }
    });
    mounts.recovery.append(button, status);
    mounts.recovery.hidden = false;
    return {
      readSetpoint: reader.readSetpoint,
      focusTerminal: view.focus,
      openConsole: () => consoleSession.open(),
      async verify() {
        const verdict = await reader.verify(runHandler);
        const { progress } = verdict;
        const message = progress.service === true
          ? say("復旧を確認しました。営業を再開できます。", "Recovery verified. The restaurant can reopen.")
          : say("未確認の復旧項目があります。復旧状況を確認してください。", "Some recovery checks are not yet complete. Check the recovery status.");
        return { ...verdict, message };
      },
      stop,
    };
  } catch (error) {
    await stop().catch(() => undefined);
    throw error;
  }
}
