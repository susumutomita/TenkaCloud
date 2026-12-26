/**
 * Issue #2106: pure `metadata.json:scoring`
 * section parsers for Pack authoring in TypeScript. The host reads the same section in
 * `rust/crates/cloud/src/exercise.rs` and `rust/crates/docker/src/definition.rs`.
 *
 * Everything here is pure and deterministic (no I/O, no env, no clock).
 *
 * 8 builtin kinds (the original five generic kinds + #1796 multi-flag + #2070 composite-probe
 * + #2252 multi-verify for local container problems):
 *   - `flag`              — single submission (Challenge, submission scoring)
 *   - `multi-flag`        — N independent flags in one problem, partial points
 *   - `multi-verify`      — N container-judged checkpoints (docker local-play), partial points
 *   - `uptime-flat`       — independent endpoint probes, points when all OK
 *   - `uptime-multi`      — N slots AND-probed, points all OK / failure penalty
 *   - `phased-polling`    — time-based score rules, platform classification + bonus
 *   - `attack-detection`  — counter-delta detection in stack output
 *   - `composite-probe`   — one probe per composite target (#2070)
 *
 * Issue #2225: each kind's types + parser live in `scoring-metadata/<kind>.ts`. This module
 * owns the discriminated union and the `parseScoringMetadata` dispatcher.
 */

import type { AttackDetectionScoringMetadata } from "./scoring-metadata/attack-detection.js";
import { parseAttackDetection } from "./scoring-metadata/attack-detection.js";
import type { CompositeProbeScoringMetadata } from "./scoring-metadata/composite.js";
import { parseCompositeProbe } from "./scoring-metadata/composite.js";
import type { FlagScoringMetadata } from "./scoring-metadata/flag.js";
import { parseFlag } from "./scoring-metadata/flag.js";
import type { MultiFlagScoringMetadata } from "./scoring-metadata/multi-flag.js";
import { parseMultiFlag } from "./scoring-metadata/multi-flag.js";
import type { MultiVerifyScoringMetadata } from "./scoring-metadata/multi-verify.js";
import { parseMultiVerify } from "./scoring-metadata/multi-verify.js";
import type { PhasedPollingScoringMetadata } from "./scoring-metadata/phased-polling.js";
import { parsePhasedPolling } from "./scoring-metadata/phased-polling.js";
import type {
  UptimeFlatScoringMetadata,
  UptimeMultiScoringMetadata,
} from "./scoring-metadata/uptime.js";
import { parseUptimeFlat, parseUptimeMulti } from "./scoring-metadata/uptime.js";

/**
 * The validated `metadata.json:scoring` section: a discriminated union over the
 * built-in scoring kinds (`flag` / `multi-flag` / `uptime-flat` (+ legacy
 * `uptime`) / `uptime-multi` / `phased-polling` / `attack-detection` /
 * `composite-probe`), keyed by `kind`. Serializable — it is exactly the shape an
 * author writes and the scoring engine reads.
 */
export type ProblemScoringMetadata =
  | FlagScoringMetadata
  | MultiFlagScoringMetadata
  | MultiVerifyScoringMetadata
  | UptimeFlatScoringMetadata
  | UptimeMultiScoringMetadata
  | PhasedPollingScoringMetadata
  | AttackDetectionScoringMetadata
  | CompositeProbeScoringMetadata;

/**
 * Narrow one `scoring` value to {@link ProblemScoringMetadata}, or `undefined`
 * when malformed. Legacy `kind: "uptime"` normalizes to `uptime-flat` semantics
 * while preserving the literal so legacy metadata views stay compatible.
 */
export function parseScoringMetadata(value: unknown): ProblemScoringMetadata | undefined {
  if (!value || typeof value !== "object") return undefined;
  const v = value as { kind?: unknown };
  if (v.kind === "flag") return parseFlag(value);
  if (v.kind === "multi-flag") return parseMultiFlag(value);
  if (v.kind === "multi-verify") return parseMultiVerify(value);
  if (v.kind === "uptime" || v.kind === "uptime-flat") return parseUptimeFlat(value, v.kind);
  if (v.kind === "uptime-multi") return parseUptimeMulti(value);
  if (v.kind === "phased-polling") return parsePhasedPolling(value);
  if (v.kind === "attack-detection") return parseAttackDetection(value);
  if (v.kind === "composite-probe") return parseCompositeProbe(value);
  return undefined;
}
