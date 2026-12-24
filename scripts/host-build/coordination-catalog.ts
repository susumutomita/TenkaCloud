/**
 * The Battles whose reviewed panel code may enter the host's interfaces. Adding metadata alone
 * never makes a problem's code executable there. The executable reviews the same Battles in
 * `rust/crates/core/src/coordination.rs`.
 */
const reviewedCoordinationBattles: readonly string[] = [
  "crypto-battle",
  // Retained editions of events created before the catalog renamed this battle.
  "ac26-crypto-battle",
  "forensic-casebook",
  "pi-siege",
  "session-defense",
  "tenant-boundary-duel",
];
export const reviewedCoordinationPaths = reviewedCoordinationBattles.map(
  (problemId) => `battles/${problemId}`,
);
export function isReviewedCoordination(problemId: unknown): boolean {
  return typeof problemId === "string" && reviewedCoordinationBattles.includes(problemId);
}
