import { practiceVerdict, readVerifiedRecovery } from "./parity.mjs";

const app = "/home/simhost/read-exercise";
const maxReadback = 256 * 1024;

// Keep the same trusted snapshot/defense contract as the older runtime. No
// participant token, operator token or unrestricted command comes back here.
export async function prepareArm64Readbacks(guest, { signal } = {}) {
  signal?.throwIfAborted();
  const installed = await guest.command("/usr/bin/install", [
    "-m", "0500", "-o", "simhost", "/mnt/tenka-practice/console-op", app,
  ], { user: "root" });
  if (installed.exitCode !== 0) throw new Error("Could not install the native recovery reader");

  async function read(kind) {
    signal?.throwIfAborted();
    const result = await guest.command(app, ["--read-arm64", kind], { user: "simhost" });
    signal?.throwIfAborted();
    if (result.exitCode || typeof result.stdout !== "string" || result.stdout.length > maxReadback) {
      throw new Error("Native exercise readback unavailable");
    }
    const reply = JSON.parse(result.stdout);
    if (reply.status !== 200 || reply.body === null || typeof reply.body !== "object" || Array.isArray(reply.body)) {
      throw new Error("Native exercise readback did not complete");
    }
    return reply.body;
  }
  return {
    readSetpoint: () => read("device-setpoint"),
    readEvidence: () => read("evidence-snapshot"),
    async verify(runHandler) {
      const observation = await readVerifiedRecovery(
        () => read("recovery-snapshot"), () => read("defense-readback"), runHandler,
      );
      return practiceVerdict(observation);
    },
  };
}
