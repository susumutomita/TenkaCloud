import Box from "@cloudscape-design/components/box";
import Container from "@cloudscape-design/components/container";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import Header from "@cloudscape-design/components/header";
import KeyValuePairs from "@cloudscape-design/components/key-value-pairs";
import SpaceBetween from "@cloudscape-design/components/space-between";
import StatusIndicator, {
  type StatusIndicatorProps,
} from "@cloudscape-design/components/status-indicator";
import Table from "@cloudscape-design/components/table";
import type { RecoveryJudgement, RecoveryVerdict } from "@tenkacloud/portal-contracts";
import type { EventDetail, TeamSummary } from "../../api/events-client";
import { groupByDivision } from "../../lib/divisions";

type Translate = (key: string, params?: Readonly<Record<string, string | number>>) => string;

const VERDICT_TYPE: Record<RecoveryVerdict, StatusIndicatorProps.Type> = {
  recovered: "success",
  unstable: "warning",
  down: "error",
  insufficient: "pending",
  violation: "error",
};

interface JudgementRow {
  readonly team: TeamSummary;
  readonly judgement: RecoveryJudgement;
}

function formatMinute(checkedAt: string): string {
  return new Date(checkedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** 判定の根拠にした分ごとの観測。同じ記録からは、いつ見ても同じ判定になる。 */
function ObservationList({
  judgement,
  t,
}: {
  readonly judgement: RecoveryJudgement;
  readonly t: Translate;
}) {
  const { observations } = judgement;
  if (observations.length === 0) {
    return <Box color="text-status-inactive">{t("divisions.observations_empty")}</Box>;
  }
  return (
    <ExpandableSection headerText={t("divisions.observations", { count: observations.length })}>
      <ul>
        {observations.map((observation) => (
          <li key={observation.minute}>
            {formatMinute(observation.checkedAt)}{" "}
            {Object.entries(observation.services)
              .map(([service, ok]) =>
                t(ok ? "divisions.service_ok" : "divisions.service_failed", { service }),
              )
              .join(" / ")}
            {!observation.ownServer && ` (${t("divisions.not_own_server")})`}
          </li>
        ))}
      </ul>
    </ExpandableSection>
  );
}

function instructionState(team: TeamSummary, t: Translate): string {
  if (team.division !== "ai") return "—";
  return team.instructionSentAt
    ? t("divisions.instruction_sent", { time: new Date(team.instructionSentAt).toLocaleString() })
    : t("divisions.instruction_not_sent");
}

/** Issue #3591: 共通の条件と、部門ごとの復旧の判定。部門を分けていない大会では何も出さない。 */
export function EventDivisionsPanel({
  detail,
  t,
}: {
  readonly detail: EventDetail;
  readonly t: Translate;
}) {
  if (!detail.divisions) return null;
  const rows: JudgementRow[] = detail.teams.flatMap((team) =>
    (team.recovery ?? []).map((judgement) => ({ team, judgement })),
  );
  return (
    <Container
      header={
        <Header variant="h2" description={t("divisions.recovery_description")}>
          {t("divisions.recovery_header")}
        </Header>
      }
    >
      <SpaceBetween size="l">
        <KeyValuePairs
          columns={2}
          items={[
            { label: t("divisions.agent_model"), value: detail.divisions.agentModel },
            { label: t("divisions.agent_budget"), value: detail.divisions.agentBudget },
          ]}
        />
        <Box color="text-body-secondary">{t("divisions.unverified_note")}</Box>
        {groupByDivision(rows, (row) => row.team.division).map((group) => {
          const title = group.division
            ? t(`divisions.name_${group.division}`)
            : t("divisions.recovery_header");
          return (
            <Table<JudgementRow>
              key={title}
              variant="embedded"
              header={<Header variant="h3">{title}</Header>}
              ariaLabels={{ tableLabel: title }}
              items={[...group.rows]}
              trackBy={({ team, judgement }) => `${team.teamId}:${judgement.problemId}`}
              columnDefinitions={[
                {
                  id: "team",
                  header: t("divisions.col_team"),
                  cell: ({ team }) => team.displayName ?? team.internalSlug,
                },
                {
                  id: "problem",
                  header: t("divisions.col_problem"),
                  cell: ({ judgement }) => <code>{judgement.problemId}</code>,
                },
                {
                  id: "verdict",
                  header: t("divisions.col_verdict"),
                  cell: ({ judgement }) => (
                    <StatusIndicator type={VERDICT_TYPE[judgement.verdict]}>
                      {t(`divisions.verdict_${judgement.verdict}`)}
                    </StatusIndicator>
                  ),
                },
                {
                  id: "minutes",
                  header: t("divisions.col_minutes"),
                  cell: ({ judgement }) =>
                    t("divisions.minutes", {
                      healthy: judgement.healthyMinutes,
                      required: judgement.requiredMinutes,
                    }),
                },
                {
                  id: "observations",
                  header: t("divisions.col_observations"),
                  cell: ({ judgement }) => <ObservationList judgement={judgement} t={t} />,
                },
                ...(group.division === "ai"
                  ? [
                      {
                        id: "instruction",
                        header: t("divisions.col_instruction"),
                        cell: ({ team }: JudgementRow) => instructionState(team, t),
                      },
                    ]
                  : []),
              ]}
            />
          );
        })}
      </SpaceBetween>
    </Container>
  );
}
