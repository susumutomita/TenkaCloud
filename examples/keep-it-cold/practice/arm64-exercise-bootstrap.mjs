// Owns the simulator and competition fixture bootstrap in one guest. A
// caller must supply checksum-verified Simulator and seeder artifacts before
// making the participant terminal or console available.
async function waitForProtectedSimulator(guest, signal, retries, pause) {
  for (let attempt = 0; attempt < retries; attempt++) {
    signal?.throwIfAborted();
    try {
      const response = await guest.consoleBootstrap("/_simulator/v1/capabilities");
      // The only acceptable initial response proves the native gate is active.
      if (response.status === 401) return;
      if (response.ok) throw new TypeError("Practice Simulator unexpectedly accepts anonymous requests");
    } catch (error) {
      if (error instanceof TypeError && error.message.includes("unexpectedly accepts")) throw error;
    }
    await pause();
  }
  throw new Error("Practice Simulator is not ready");
}

export async function bootstrapArm64Exercise(guest, {
  signal, retries = 80, pause = () => new Promise((resolve) => setTimeout(resolve, 250)),
} = {}) {
  signal?.throwIfAborted();
  await guest.startSimulator();
  await waitForProtectedSimulator(guest, signal, retries, pause);
  const executable = "/home/simhost/seed-exercise";
  const installed = await guest.command("/usr/bin/install", [
    "-m", "0500", "-o", "simhost", "/mnt/tenka-practice/guest-seed", executable,
  ], { user: "root" });
  if (installed.exitCode !== 0) throw new Error("Could not install the practice seed");
  signal?.throwIfAborted();
  const seeded = await guest.command("/usr/bin/env", [
    "TENKA_FRIDGE_TOKEN_FILE=/home/simhost/server-token", executable,
  ], { user: "simhost" });
  signal?.throwIfAborted();
  if (seeded.exitCode !== 0) throw new Error("Could not prepare the refrigerator exercise");
}
