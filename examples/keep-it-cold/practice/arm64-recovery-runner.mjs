import { createRecoveryRunner } from "./parity.mjs";

// The same evaluator and limits as the 32-bit exercise. The emulated 64-bit
// guest slows the whole page, so allow the Python runtime longer to load.
export function createArm64RecoveryRunner(options) {
  return createRecoveryRunner({ startupMs: 35_000, ...options });
}
