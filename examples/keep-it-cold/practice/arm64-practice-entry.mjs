import { prepareArm64PracticeCLI } from "./arm64-practice-cli.mjs";
import { loadArm64PracticePayload } from "./arm64-practice-payload.mjs";
import { createArm64RecoveryRunner } from "./arm64-recovery-runner.mjs";

// The release selector supplies fixed pins and verified vendor modules. This
// entry shares the parent game API; booting assets alone never marks it ready.
export function createArm64PracticeEntry({
  createKernel, distro, Terminal, FitAddon, manifestURL, manifestPin,
  compose, mountParticipantConsole, signal, fetchAsset, WorkerClass,
}) {
  if (typeof compose !== "function" || typeof mountParticipantConsole !== "function") {
    throw new TypeError("The ARM64 practice release is incomplete");
  }
  return async function startSharedPractice(document, onVerify, onProgress = () => undefined, onActivity = () => undefined) {
    const attempt = new AbortController();
    const active = signal ? AbortSignal.any([signal, attempt.signal]) : attempt.signal;
    const say = (ja, en) => document.documentElement.lang === "ja" ? ja : en;
    try {
      active.throwIfAborted();
      onProgress(say("演習素材を確認しています", "Checking exercise files"),
        say("64ビットLinux用の実行ファイルを読み込んでいます", "Loading the 64-bit Linux executables"));
      const files = await loadArm64PracticePayload(manifestURL, manifestPin, { fetchAsset, signal: active });
      active.throwIfAborted();
      const session = await compose(document, onVerify, onProgress, {
        createKernel, distro, files, Terminal, FitAddon, mountParticipantConsole,
        prepareParticipantCLI: prepareArm64PracticeCLI,
        runHandler: createArm64RecoveryRunner({ signal: active, WorkerClass }),
        onActivity,
        signal: active,
      });
      if (active.aborted) {
        await session.stop();
        active.throwIfAborted();
      }
      let closing;
      return {
        ...session,
        stop() {
          if (!closing) {
            closing = Promise.resolve().then(() => session.stop());
            attempt.abort();
          }
          return closing;
        },
      };
    } catch (error) {
      attempt.abort();
      throw error;
    }
  };
}
