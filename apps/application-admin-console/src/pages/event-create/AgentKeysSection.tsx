import Box from "@cloudscape-design/components/box";
import Header from "@cloudscape-design/components/header";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import type { CreateEventResponse } from "../../api/events-client";
import { OneTimeSecretCopyButton } from "../../components/OneTimeSecretCopyButton";
import { useT } from "../../i18n";

type CreatedTeam = CreateEventResponse["teams"][number];

/**
 * Issue #3591: the AI agent's keys, apart from the login keys. They go to the agent runtime, so
 * neither the login-key list nor its "copy all" may contain them.
 */
export function AgentKeysSection({
  teams,
  disabled,
  onPendingChange,
}: {
  readonly teams: readonly CreatedTeam[];
  readonly disabled: boolean;
  readonly onPendingChange: (pending: boolean) => void;
}) {
  const t = useT();
  const withKeys = teams.filter((team) => team.agentKey);
  if (withKeys.length === 0) return null;
  return (
    <SpaceBetween size="s">
      <Table<CreatedTeam>
        variant="embedded"
        header={
          <Header variant="h3" description={t("divisions.agent_keys_description")}>
            {t("divisions.agent_keys_header")}
          </Header>
        }
        ariaLabels={{ tableLabel: t("divisions.agent_keys_header") }}
        items={withKeys}
        columnDefinitions={[
          {
            id: "team",
            header: t("event_create.login_keys_team"),
            cell: (team) => <code>{team.internalSlug}</code>,
          },
          {
            id: "division",
            header: t("divisions.col_division"),
            cell: (team) => team.division && t(`divisions.name_${team.division}`),
          },
          {
            id: "key",
            header: t("divisions.agent_key"),
            cell: (team) => <Box variant="code">{team.agentKey}</Box>,
          },
        ]}
      />
      <Box float="right">
        <OneTimeSecretCopyButton
          textToCopy={withKeys.map((team) => `${team.internalSlug}\t${team.agentKey}`).join("\n")}
          copyLabel={t("divisions.agent_keys_copy_all")}
          copyingLabel={t("event_create.login_keys_copying")}
          copiedLabel={t("event_create.login_keys_copied")}
          failedLabel={t("event_create.login_keys_copy_failed")}
          disabled={disabled}
          onPendingChange={onPendingChange}
        />
      </Box>
    </SpaceBetween>
  );
}
