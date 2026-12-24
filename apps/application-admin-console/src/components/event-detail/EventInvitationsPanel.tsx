import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import FormField from "@cloudscape-design/components/form-field";
import Input from "@cloudscape-design/components/input";
import Multiselect, { type MultiselectProps } from "@cloudscape-design/components/multiselect";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import { useCallback, useState } from "react";
import type { ApiClient } from "../../api/client";
import type { EventDetail } from "../../api/events-client";
import {
  type Invitation,
  invite,
  listInvitations,
  listMembers,
  type Member,
  showOut,
} from "../../api/members-client";
import { useAttempt } from "../../hooks/useAttempt";
import { usePollingList } from "../../hooks/usePollingList";
import { useT } from "../../i18n";
import { InvitationCodes } from "../InvitationCodes";

const REFRESH_MS = 30_000;
const DEFAULT_HOURS = 72;

/** Who plays in this event, where people sign in one by one instead of with their team's key. */
export function EventInvitationsPanel({
  apiClient,
  canMutate,
  detail,
  portalUrl,
}: {
  readonly apiClient: ApiClient;
  readonly canMutate: boolean;
  readonly detail: EventDetail;
  readonly portalUrl: string;
}) {
  const t = useT();
  const [teams, setTeams] = useState<readonly MultiselectProps.Option[]>([]);
  const [perTeam, setPerTeam] = useState("1");
  const [label, setLabel] = useState("");
  const [created, setCreated] = useState<readonly Invitation[]>([]);
  const { eventId } = detail;
  const playing = useCallback(
    async () =>
      (await listMembers(apiClient)).items.filter(
        (member) => member.enabled && member.teams.some((team) => team.eventId === eventId),
      ),
    [apiClient, eventId],
  );
  const open = useCallback(
    async () =>
      (await listInvitations(apiClient)).items.filter(
        (item) => item.eventId === eventId && item.status === "open",
      ),
    [apiClient, eventId],
  );
  const members = usePollingList(canMutate ? playing : null, REFRESH_MS);
  const invitations = usePollingList(canMutate ? open : null, REFRESH_MS);
  const teamOf = (member: Member) => member.teams.find((team) => team.eventId === eventId);
  const { attempt, busy, failure } = useAttempt(() =>
    Promise.all([members.refresh(), invitations.refresh()]),
  );
  const count = Number(perTeam);
  const valid = Number.isInteger(count) && count >= 1 && count <= 50;
  const create = () =>
    attempt(async () => {
      const teamIds = teams.flatMap((team) => (team.value ? [team.value] : []));
      const answer = await invite(apiClient, {
        eventId,
        perTeam: count,
        hours: DEFAULT_HOURS,
        ...(teamIds.length > 0 ? { teamIds } : {}),
        ...(label.trim() ? { label: label.trim() } : {}),
      });
      setCreated(answer.items);
    });
  const remove = (member: Member) => {
    if (!window.confirm(t("members.show_out_confirm", { name: member.label ?? member.memberId })))
      return;
    attempt(() => showOut(apiClient, member.memberId));
  };
  const error = failure ?? members.error ?? invitations.error;

  return (
    <ExpandableSection
      variant="container"
      defaultExpanded
      headerText={t("members.participants_header", { count: members.items?.length ?? 0 })}
      headerDescription={t("members.participants_description")}
    >
      <SpaceBetween size="m">
        {error && <Alert type="error">{error}</Alert>}
        {canMutate && (
          <SpaceBetween direction="horizontal" size="s" alignItems="end">
            <FormField label={t("members.teams_label")}>
              <Multiselect
                selectedOptions={[...teams]}
                onChange={({ detail: change }) => setTeams(change.selectedOptions)}
                options={detail.teams.map((team) => ({
                  value: team.teamId,
                  label: team.displayName ?? team.internalSlug,
                }))}
                placeholder={t("members.teams_all")}
                ariaLabel={t("members.teams_label")}
              />
            </FormField>
            <FormField
              label={t("members.per_team_label")}
              errorText={valid ? undefined : t("members.per_team_invalid")}
            >
              <Input
                type="number"
                value={perTeam}
                onChange={({ detail: change }) => setPerTeam(change.value)}
              />
            </FormField>
            <FormField label={t("members.label_label")}>
              <Input
                value={label}
                placeholder={t("members.label_example")}
                onChange={({ detail: change }) => setLabel(change.value)}
              />
            </FormField>
            <Button
              variant="primary"
              loading={busy}
              disabled={!valid || detail.teams.length === 0}
              onClick={create}
            >
              {t("members.create_invitations")}
            </Button>
          </SpaceBetween>
        )}
        <InvitationCodes invitations={created} address={portalUrl} />
        <Box color="text-body-secondary">
          {t("members.open_count", { count: invitations.items?.length ?? 0 })}
        </Box>
        <Table
          variant="embedded"
          items={[...(members.items ?? [])]}
          trackBy="memberId"
          columnDefinitions={[
            {
              id: "member",
              header: t("members.col_member"),
              cell: (member) => member.label ?? <code>{member.memberId.slice(0, 8)}</code>,
            },
            {
              id: "team",
              header: t("members.col_team"),
              cell: (member) => teamOf(member)?.teamName ?? teamOf(member)?.teamId,
            },
            {
              id: "action",
              header: t("members.col_action"),
              cell: (member) => (
                <Button
                  disabled={busy || !canMutate || member.role !== undefined}
                  onClick={() => remove(member)}
                >
                  {t("members.show_out")}
                </Button>
              ),
            },
          ]}
          empty={<Box>{t("members.participants_empty")}</Box>}
        />
      </SpaceBetween>
    </ExpandableSection>
  );
}
