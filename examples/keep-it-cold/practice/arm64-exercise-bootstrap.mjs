// Owns the simulator and competition fixture bootstrap in one guest. A
// caller must supply checksum-verified Simulator and seeder artifacts before
// making the participant terminal or console available.
async function waitForProtectedSimulator(guest, signal, retries, pause) {
  for (let attempt = 0; attempt < retries; attempt++) {
    signal?.throwIfAborted();
    const response = await guest.consoleBootstrap("/_simulator/v1/capabilities").catch(() => null);
    // The only acceptable initial response proves the native gate is active.
    if (response?.status === 401) return;
    if (response?.ok) throw new Error("Practice Simulator unexpectedly accepts anonymous requests");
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
  const logs = await guest.command("/usr/bin/install", [
    "-d", "-m", "0755", "-o", "simhost", "/var/lib/tenka-fridge-logs",
  ], { user: "root" });
  if (logs.exitCode !== 0) throw new Error("Could not prepare the read-only practice logs");
  const executable = "/home/simhost/seed-exercise";
  const installed = await guest.command("/usr/bin/install", [
    "-m", "0500", "-o", "simhost", "/mnt/tenka-practice/guest-seed", executable,
  ], { user: "root" });
  if (installed.exitCode !== 0) throw new Error("Could not install the practice seed");
  signal?.throwIfAborted();
  const seeded = await guest.command("/usr/bin/env", [
    "TENKA_FRIDGE_TOKEN_FILE=/home/simhost/server-token", "TENKA_FRIDGE_READABLE_LOGS=1", "TENKA_FRIDGE_ARM64_PARTICIPANT=1", executable,
  ], { user: "simhost" });
  signal?.throwIfAborted();
  if (seeded.exitCode !== 0) throw new Error("Could not prepare the refrigerator exercise");
}
