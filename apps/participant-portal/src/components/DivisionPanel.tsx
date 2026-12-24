import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Container from "@cloudscape-design/components/container";
import Header from "@cloudscape-design/components/header";
import KeyValuePairs from "@cloudscape-design/components/key-value-pairs";
import SpaceBetween from "@cloudscape-design/components/space-between";
import StatusIndicator, {
  type StatusIndicatorProps,
} from "@cloudscape-design/components/status-indicator";
import type {
  ParticipantTeamView,
  RecoveryStatus,
  RecoveryVerdict,
  TeamDivisionView,
} from "../api/portal-client";
import { useI18n, useT } from "../i18n";
import { DivisionInstruction } from "./DivisionInstruction";
import { localizeProblem, resolveProblemTitle } from "./ProblemPanel.helpers";

const VERDICT_TYPE: Record<RecoveryVerdict, StatusIndicatorProps.Type> = {
  recovered: "success",
  unstable: "warning",
  down: "error",
  insufficient: "pending",
  violation: "error",
};

/** 閲覧しかできない間、効かない操作の代わりに理由を出す。 */
export function DivisionReadOnlyNotice({ division }: { readonly division?: TeamDivisionView }) {
  const t = useT();
  if (!division?.readOnly) return null;
  const prefix = division.actor === "agent" ? "division.agent_read_only" : "division.read_only";
  return (
    <Alert type="info" header={t(`${prefix}_header`)}>
      {t(`${prefix}_body`)}
    </Alert>
  );
}

function RecoveryRow({
  status,
  title,
}: {
  readonly status: RecoveryStatus;
  readonly title: string;
}) {
  const t = useT();
  return (
    <div>
      <Box variant="awsui-key-label">{title}</Box>
      <StatusIndicator type={VERDICT_TYPE[status.verdict]}>
        {t(`division.verdict_${status.verdict}`)}
      </StatusIndicator>
      <Box>
        {t("division.recovery_minutes", {
          healthy: status.healthyMinutes,
          required: status.requiredMinutes,
        })}
      </Box>
      <Box color="text-body-secondary">{t(`division.detail_${status.verdict}`)}</Box>
    </div>
  );
}

function RecoveryList({ view }: { readonly view: ParticipantTeamView }) {
  const { locale, t } = useI18n();
  const statuses = view.division?.recovery ?? [];
  const required = statuses[0]?.requiredMinutes;
  if (required === undefined) return null;
  const titleOf = (problemId: string) => {
    const problem = view.problems.find((candidate) => candidate.problemId === problemId);
    return problem ? resolveProblemTitle(localizeProblem(problem, locale)) : problemId;
  };
  return (
    <Container
      header={
        <Header variant="h2" description={t("division.recovery_description", { required })}>
          {t("division.recovery_header")}
        </Header>
      }
    >
      <SpaceBetween size="m">
        {statuses.map((status) => (
          <RecoveryRow key={status.problemId} status={status} title={titleOf(status.problemId)} />
        ))}
      </SpaceBetween>
    </Container>
  );
}

/** Issue #3591: 自分の部門、誰が操作できるか、共通の条件、指示、復旧の判定をホームに出す。 */
export function DivisionPanel({
  view,
  apiBaseUrl,
  sessionToken,
  onChanged,
}: {
  readonly view: ParticipantTeamView;
  readonly apiBaseUrl: string;
  readonly sessionToken: string;
  readonly onChanged: () => Promise<void>;
}) {
  const t = useT();
  const { division } = view;
  if (!division) return null;
  return (
    <SpaceBetween size="l">
      <Container
        header={
          <Header variant="h2" description={t(`division.rule_${division.division}`)}>
            {t("division.header", { name: t(`division.name_${division.division}`) })}
          </Header>
        }
      >
        <SpaceBetween size="m">
          <KeyValuePairs
            columns={3}
            items={[
              { label: t("division.actor_label"), value: t(`division.actor_${division.actor}`) },
              ...(division.division === "human"
                ? []
                : [
                    { label: t("division.model_label"), value: division.agentModel },
                    { label: t("division.budget_label"), value: division.agentBudget },
                  ]),
            ]}
          />
          {division.division !== "human" && (
            <Box color="text-body-secondary">{t("division.conditions_note")}</Box>
          )}
        </SpaceBetween>
      </Container>
      {division.instruction && (
        <Container header={<Header variant="h2">{t("division.instruction_header")}</Header>}>
          <DivisionInstruction
            apiBaseUrl={apiBaseUrl}
            sessionToken={sessionToken}
            instruction={division.instruction}
            canSend={division.actor === "human"}
            onChanged={onChanged}
          />
        </Container>
      )}
      <RecoveryList view={view} />
    </SpaceBetween>
  );
}
