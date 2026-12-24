/**
 * Issue #3591: one recovery Battle, three divisions that differ only in who may operate.
 * Local hosting only; the cloud never sends these fields.
 */
export const TEAM_DIVISIONS = ["human", "pair", "ai"] as const;
export type TeamDivision = (typeof TEAM_DIVISIONS)[number];

/** Which of a team's two credentials signed in. The host decides it, never the request. */
export type DivisionActor = "human" | "agent";

/** Fixed when the event is created. One value for every team keeps the first round comparable. */
export interface EventDivisions {
  readonly agentModel: string;
  readonly agentBudget: string;
}

export const DIVISION_TEXT_MAX_LENGTH = 120;
export const DIVISION_INSTRUCTION_MAX_LENGTH = 8000;

/**
 * - `recovered`: every service answered for the required consecutive finished minutes.
 * - `unstable`: answering now, but a failure or a redeploy broke the run.
 * - `down`: at least one service failed in the latest finished minute.
 * - `insufficient`: a minute the judgement needs was not observed.
 * - `violation`: an observation was not of the team's own server.
 */
export type RecoveryVerdict = "recovered" | "unstable" | "down" | "insufficient" | "violation";

export interface RecoveryStatus {
  readonly problemId: string;
  readonly verdict: RecoveryVerdict;
  readonly healthyMinutes: number;
  readonly requiredMinutes: number;
}

/** One finished minute as the host observed it. */
export interface RecoveryObservation {
  /** Minutes since the Unix epoch. */
  readonly minute: number;
  readonly checkedAt: string;
  /** Changes when the environment is redeployed. */
  readonly generation: string;
  readonly services: Readonly<Record<string, boolean>>;
  readonly ownServer: boolean;
}

/** Judging `observations` again over the same minutes gives the same verdict. */
export interface RecoveryJudgement extends RecoveryStatus {
  readonly firstMinute: number;
  readonly lastMinute: number;
  readonly observations: readonly RecoveryObservation[];
}

/** The AI division's one instruction. The agent receives `text` only after the start. */
export interface DivisionInstructionView {
  readonly sentAt?: string;
  readonly text?: string;
  /** This signed-in person may still send it. */
  readonly open: boolean;
}

export interface TeamDivisionView extends EventDivisions {
  readonly division: TeamDivision;
  readonly actor: DivisionActor;
  /** True while this credential may only read. */
  readonly readOnly: boolean;
  /** Present for the AI division only. */
  readonly instruction?: DivisionInstructionView;
  readonly recovery: readonly RecoveryStatus[];
}
