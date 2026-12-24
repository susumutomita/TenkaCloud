import { TEAM_DIVISIONS, type TeamDivision } from "@tenkacloud/portal-contracts";

export interface DivisionGroup<Row> {
  /** Absent in an event without divisions, which keeps its single ranking. */
  readonly division?: TeamDivision;
  readonly rows: readonly Row[];
}

/** Issue #3591: divisions never share a ranking, so every ranking is built per group. */
export function groupByDivision<Row>(
  rows: readonly Row[],
  divisionOf: (row: Row) => TeamDivision | undefined,
): readonly DivisionGroup<Row>[] {
  if (!rows.some((row) => divisionOf(row))) return [{ rows }];
  // A row without a division would be a host fault; show it apart instead of dropping it.
  return [...TEAM_DIVISIONS, undefined]
    .map((division) => ({ division, rows: rows.filter((row) => divisionOf(row) === division) }))
    .filter((group) => group.rows.length > 0);
}
