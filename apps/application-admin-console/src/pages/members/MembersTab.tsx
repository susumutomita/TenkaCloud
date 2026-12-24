import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import Input from "@cloudscape-design/components/input";
import Select from "@cloudscape-design/components/select";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import { StatusBadge } from "@tenkacloud/web-kit";
import { useCallback, useState } from "react";
import type { ApiClient } from "../../api/client";
import {
  changeMember,
  listMembers,
  type Member,
  ORGANIZER_ROLES,
  type OrganizerRole,
  showOut,
} from "../../api/members-client";
import { useAttempt } from "../../hooks/useAttempt";
import { usePollingList } from "../../hooks/usePollingList";
import { useLang, useT } from "../../i18n";
import { formatDateTime } from "../../lib/format";

const REFRESH_MS = 30_000;

/** Everybody who signed in once, and what they may do now. */
export function MembersTab({ apiClient }: { readonly apiClient: ApiClient }) {
  const t = useT();
  const lang = useLang();
  /** Somebody who was shown out, while a cloud still lets them in. */
  const [lingering, setLingering] = useState<string | null>(null);
  const fetcher = useCallback(async () => (await listMembers(apiClient)).items, [apiClient]);
  const members = usePollingList(fetcher, REFRESH_MS);
  const { attempt, busy, failure } = useAttempt(members.refresh);

  const change = (member: Member, role: OrganizerRole) =>
    attempt(() => changeMember(apiClient, member.memberId, { role }));
  const remove = (member: Member) => {
    if (!window.confirm(t("members.show_out_confirm", { name: member.label ?? member.memberId })))
      return;
    attempt(async () => {
      const { cloudAccessUntil } = await showOut(apiClient, member.memberId);
      const lasts = cloudAccessUntil !== undefined && Date.parse(cloudAccessUntil) > Date.now();
      setLingering(lasts ? formatDateTime(cloudAccessUntil, lang) : null);
    });
  };
  const error = failure ?? members.error;

  return (
    <SpaceBetween size="m">
      {error && <Alert type="error">{error}</Alert>}
      {lingering && (
        <Alert type="warning" header={t("members.cloud_access_header")}>
          {t("members.cloud_access_body", { until: lingering })}
        </Alert>
      )}
      <Table
        variant="embedded"
        loading={members.items === null && !error}
        items={[...(members.items ?? [])]}
        trackBy="memberId"
        submitEdit={(member, _column, label) =>
          changeMember(apiClient, member.memberId, { label: String(label) }).then(members.refresh)
        }
        columnDefinitions={[
          {
            id: "member",
            header: t("members.col_member"),
            editConfig: {
              ariaLabel: t("members.label_label"),
              editIconAriaLabel: t("members.label_edit"),
              editingCell: (member, { currentValue, setValue }) => (
                <Input
                  autoFocus
                  ariaLabel={t("members.label_label")}
                  value={currentValue ?? member.label ?? ""}
                  onChange={({ detail }) => setValue(detail.value)}
                />
              ),
            },
            cell: (member) => (
              <>
                {member.label && <div>{member.label}</div>}
                {member.memberId === apiClient.memberId && <div>{t("members.you")}</div>}
                <Box variant="small">
                  <code>{member.memberId}</code>
                </Box>
              </>
            ),
          },
          {
            id: "role",
            header: t("members.col_role"),
            cell: (member) =>
              member.enabled && member.role ? (
                <Select
                  ariaLabel={t("members.col_role")}
                  disabled={busy}
                  selectedOption={{ value: member.role, label: t(`members.role_${member.role}`) }}
                  options={ORGANIZER_ROLES.map((role) => ({
                    value: role,
                    label: t(`members.role_${role}`),
                  }))}
                  onChange={({ detail }) => {
                    const role = ORGANIZER_ROLES.find((it) => it === detail.selectedOption.value);
                    if (role && role !== member.role) change(member, role);
                  }}
                />
              ) : (
                t(`members.role_${member.role ?? "participant"}`)
              ),
          },
          {
            id: "teams",
            header: t("members.col_team"),
            cell: (member) => member.teams.map((team) => team.teamName ?? team.teamId).join(", "),
          },
          {
            id: "seen",
            header: t("members.col_signed_in"),
            cell: (member) => formatDateTime(member.signedInAt, lang),
          },
          {
            id: "status",
            header: t("members.col_status"),
            cell: (member) => (
              <StatusBadge tone={member.enabled ? "success" : "pending"}>
                {t(member.enabled ? "members.enabled" : "members.shown_out")}
              </StatusBadge>
            ),
          },
          {
            id: "action",
            header: t("members.col_action"),
            cell: (member) =>
              member.enabled && (
                <Button disabled={busy} onClick={() => remove(member)}>
                  {t("members.show_out")}
                </Button>
              ),
          },
        ]}
        empty={<Box>{t("members.empty")}</Box>}
      />
    </SpaceBetween>
  );
}
