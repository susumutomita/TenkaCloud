import {
  DIVISION_TEXT_MAX_LENGTH,
  type EventDivisions,
  type TeamDivision,
} from "@tenkacloud/portal-contracts";
import type { ProblemRow, TeamRow } from "./helpers";

/** Issue #3591: what the organizer typed so far, kept while the option is switched off. */
export interface DivisionDraft {
  readonly enabled: boolean;
  readonly agentModel: string;
  readonly agentBudget: string;
}

export const EMPTY_DIVISION_DRAFT: DivisionDraft = {
  enabled: false,
  agentModel: "",
  agentBudget: "",
};

export interface DivisionPlan {
  readonly enabled: boolean;
  readonly modelInvalid: boolean;
  readonly budgetInvalid: boolean;
  /** Selected problems the host cannot judge as a recovery. */
  readonly unsupportedProblems: readonly string[];
  readonly unassignedTeams: number;
  /** The rest of the form may be submitted. */
  readonly ready: boolean;
  readonly request: { readonly divisions?: EventDivisions };
  readonly teamRequest: (row: TeamRow) => { readonly division?: TeamDivision };
}

function textInvalid(value: string): boolean {
  return value.length === 0 || value.length > DIVISION_TEXT_MAX_LENGTH;
}

/** One reading of the draft feeds the form's messages, the submit button and the request. */
export function planDivisions(input: {
  /** Only the local competition host runs divisions. */
  readonly local: boolean;
  readonly draft: DivisionDraft;
  readonly teamRows: readonly TeamRow[];
  readonly problemRows: readonly ProblemRow[];
  readonly supported: ReadonlySet<string> | undefined;
}): DivisionPlan {
  if (!input.local || !input.draft.enabled) {
    return {
      enabled: false,
      modelInvalid: false,
      budgetInvalid: false,
      unsupportedProblems: [],
      unassignedTeams: 0,
      ready: true,
      request: {},
      teamRequest: () => ({}),
    };
  }
  const agentModel = input.draft.agentModel.trim();
  const agentBudget = input.draft.agentBudget.trim();
  const modelInvalid = textInvalid(agentModel);
  const budgetInvalid = textInvalid(agentBudget);
  const unsupportedProblems = input.problemRows
    .filter((row) => !input.supported?.has(row.problemId))
    .map((row) => row.problemName);
  const unassignedTeams = input.teamRows.filter((row) => !row.division).length;
  return {
    enabled: true,
    modelInvalid,
    budgetInvalid,
    unsupportedProblems,
    unassignedTeams,
    ready:
      !modelInvalid && !budgetInvalid && unsupportedProblems.length === 0 && unassignedTeams === 0,
    request: { divisions: { agentModel, agentBudget } },
    teamRequest: (row) => (row.division ? { division: row.division } : {}),
  };
}
