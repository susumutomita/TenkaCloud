import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import FormField from "@cloudscape-design/components/form-field";
import Input from "@cloudscape-design/components/input";
import Select from "@cloudscape-design/components/select";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import { StatusBadge, type StatusTone } from "@tenkacloud/web-kit";
import { useCallback, useState } from "react";
import type { ApiClient } from "../../api/client";
import {
  type Invitation,
  invite,
  listInvitations,
  ORGANIZER_ROLES,
  type OrganizerRole,
  withdraw,
} from "../../api/members-client";
import { InvitationCodes } from "../../components/InvitationCodes";
import { useAttempt } from "../../hooks/useAttempt";
import { usePollingList } from "../../hooks/usePollingList";
import { useLang, useT } from "../../i18n";
import { formatDateTime } from "../../lib/format";

const REFRESH_MS = 30_000;
const DEFAULT_HOURS = 72;
const TONES: Readonly<Record<Invitation["status"], StatusTone>> = {
  open: "info",
  used: "success",
  revoked: "pending",
  expired: "pending",
};

/** Invites organizers, and lists every invitation. Participants are invited where their event is. */
export function InvitationsTab({ apiClient }: { readonly apiClient: ApiClient }) {
  const t = useT();
  const lang = useLang();
  const [label, setLabel] = useState("");
  const [role, setRole] = useState<OrganizerRole>("Viewer");
  const [created, setCreated] = useState<readonly Invitation[]>([]);
  const fetcher = useCallback(async () => (await listInvitations(apiClient)).items, [apiClient]);
  const invitations = usePollingList(fetcher, REFRESH_MS);
  const { attempt, busy, failure } = useAttempt(invitations.refresh);
  const error = failure ?? invitations.error;
  const options = ORGANIZER_ROLES.map((value) => ({
    value,
    label: t(`members.role_${value}`),
    description: t(`members.role_${value}_can`),
  }));

  const create = () =>
    attempt(async () => {
      const name = label.trim();
      const request = { role, hours: DEFAULT_HOURS, ...(name ? { label: name } : {}) };
      setCreated((await invite(apiClient, request)).items);
      setLabel("");
    });

  return (
    <SpaceBetween size="m">
      {error && <Alert type="error">{error}</Alert>}
      <SpaceBetween direction="horizontal" size="s" alignItems="end">
        <FormField label={t("members.role_label")}>
          <Select
            selectedOption={options.find((option) => option.value === role) ?? null}
            options={options}
            onChange={({ detail }) => {
              const chosen = ORGANIZER_ROLES.find((it) => it === detail.selectedOption.value);
              if (chosen) setRole(chosen);
            }}
          />
        </FormField>
        <FormField label={t("members.label_label")} constraintText={t("members.label_hint")}>
          <Input value={label} onChange={({ detail }) => setLabel(detail.value)} />
        </FormField>
        <Button variant="primary" loading={busy} onClick={create}>
          {t("members.invite_organizer")}
        </Button>
      </SpaceBetween>
      <InvitationCodes invitations={created} address={window.location.origin} />
      <Table
        variant="embedded"
        loading={invitations.items === null && !error}
        items={[...(invitations.items ?? [])]}
        trackBy="invitationId"
        columnDefinitions={[
          {
            id: "for",
            header: t("members.col_for"),
            cell: (item) =>
              item.role ? t(`members.role_${item.role}`) : (item.teamName ?? item.teamId),
          },
          { id: "label", header: t("members.col_label"), cell: (item) => item.label },
          {
            id: "expires",
            header: t("members.col_expires"),
            cell: (item) => formatDateTime(item.expiresAt, lang),
          },
          {
            id: "status",
            header: t("members.col_status"),
            cell: (item) => (
              <StatusBadge tone={TONES[item.status]}>
                {t(`members.invitation_${item.status}`)}
              </StatusBadge>
            ),
          },
          {
            id: "action",
            header: t("members.col_action"),
            cell: (item) =>
              item.status === "open" && (
                <Button
                  disabled={busy}
                  onClick={() => attempt(() => withdraw(apiClient, item.invitationId))}
                >
                  {t("members.withdraw")}
                </Button>
              ),
          },
        ]}
        empty={<Box>{t("members.invitations_empty")}</Box>}
      />
    </SpaceBetween>
  );
}
