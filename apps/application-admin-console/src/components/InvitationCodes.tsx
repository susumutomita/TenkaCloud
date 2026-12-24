import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import type { Invitation } from "../api/members-client";
import { useLang, useT } from "../i18n";
import { formatDateTime } from "../lib/format";
import { buildInviteLink } from "../lib/invite-link";
import { OneTimeSecretCopyButton } from "./OneTimeSecretCopyButton";

/** New invitations. Their codes are in this answer only, so they are shown until they are copied. */
export function InvitationCodes({
  invitations,
  address,
}: {
  readonly invitations: readonly Invitation[];
  /** Where these people sign in. */
  readonly address: string;
}) {
  const t = useT();
  const lang = useLang();
  const subject = (item: Invitation) =>
    item.role ? t(`members.role_${item.role}`) : (item.teamName ?? item.teamId ?? "");
  const link = (item: Invitation) => buildInviteLink(address, item.code ?? "");
  const all = invitations
    .map((item) => [subject(item), item.label ?? "", link(item)].join("\t"))
    .join("\n");
  const labels = {
    copyingLabel: t("event_create.login_keys_copying"),
    copiedLabel: t("event_create.login_keys_copied"),
    failedLabel: t("event_create.login_keys_copy_failed"),
  };
  if (invitations.length === 0) return null;
  return (
    <SpaceBetween size="s">
      <Alert type="warning" header={t("members.codes_header")}>
        {t("members.codes_body")}
      </Alert>
      <Table
        variant="embedded"
        items={[...invitations]}
        columnDefinitions={[
          { id: "subject", header: t("members.col_for"), cell: subject },
          { id: "label", header: t("members.col_label"), cell: (item) => item.label },
          {
            id: "expires",
            header: t("members.col_expires"),
            cell: (item) => formatDateTime(item.expiresAt, lang),
          },
          {
            id: "copy",
            header: t("members.col_link"),
            cell: (item) => (
              <OneTimeSecretCopyButton
                textToCopy={link(item)}
                copyLabel={t("members.copy_link")}
                {...labels}
              />
            ),
          },
        ]}
      />
      <Box float="right">
        <OneTimeSecretCopyButton textToCopy={all} copyLabel={t("members.copy_links")} {...labels} />
      </Box>
    </SpaceBetween>
  );
}
