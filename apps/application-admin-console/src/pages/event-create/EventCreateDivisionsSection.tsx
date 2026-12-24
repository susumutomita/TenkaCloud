import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Checkbox from "@cloudscape-design/components/checkbox";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import FormField from "@cloudscape-design/components/form-field";
import Input from "@cloudscape-design/components/input";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { DIVISION_TEXT_MAX_LENGTH, TEAM_DIVISIONS } from "@tenkacloud/portal-contracts";
import { useT } from "../../i18n";
import type { DivisionDraft, DivisionPlan } from "./divisions";

/** Issue #3591: ローカル開催だけの選択肢。クラウドの画面には出さない。 */
export function EventCreateDivisionsSection({
  local,
  draft,
  plan,
  onChange,
}: {
  readonly local: boolean;
  readonly draft: DivisionDraft;
  readonly plan: DivisionPlan;
  readonly onChange: (patch: Partial<DivisionDraft>) => void;
}) {
  const t = useT();
  if (!local) return null;
  // 未入力の欄は説明だけにし、長すぎるときだけ誤りとして示す。
  const tooLong = (value: string) =>
    value.trim().length > DIVISION_TEXT_MAX_LENGTH
      ? t("divisions.text_too_long", { max: DIVISION_TEXT_MAX_LENGTH })
      : undefined;
  return (
    <ExpandableSection
      data-testid="divisions"
      headerText={t("divisions.create_header")}
      variant="container"
    >
      <SpaceBetween size="m">
        <Checkbox
          checked={draft.enabled}
          onChange={({ detail }) => onChange({ enabled: detail.checked })}
          description={t("divisions.create_description")}
        >
          {t("divisions.create_enable")}
        </Checkbox>
        {plan.enabled && (
          <SpaceBetween size="m">
            <ul>
              {TEAM_DIVISIONS.map((division) => (
                <li key={division}>
                  <strong>{t(`divisions.name_${division}`)}</strong>:{" "}
                  {t(`divisions.rule_${division}`)}
                </li>
              ))}
            </ul>
            <FormField
              label={t("divisions.agent_model")}
              description={t("divisions.agent_model_description")}
              errorText={tooLong(draft.agentModel)}
            >
              <Input
                value={draft.agentModel}
                onChange={({ detail }) => onChange({ agentModel: detail.value })}
              />
            </FormField>
            <FormField
              label={t("divisions.agent_budget")}
              description={t("divisions.agent_budget_description")}
              errorText={tooLong(draft.agentBudget)}
            >
              <Input
                value={draft.agentBudget}
                onChange={({ detail }) => onChange({ agentBudget: detail.value })}
              />
            </FormField>
            <Alert type="info">{t("divisions.unverified_note")}</Alert>
            {plan.unsupportedProblems.length > 0 && (
              <Alert type="error">
                {t("divisions.unsupported_problems", {
                  problems: plan.unsupportedProblems.join(", "),
                })}
              </Alert>
            )}
            {plan.unassignedTeams > 0 && (
              <Box color="text-status-warning">
                {t("divisions.unassigned_teams", { count: plan.unassignedTeams })}
              </Box>
            )}
          </SpaceBetween>
        )}
      </SpaceBetween>
    </ExpandableSection>
  );
}
