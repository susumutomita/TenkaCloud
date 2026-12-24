import Alert from "@cloudscape-design/components/alert";
import Container from "@cloudscape-design/components/container";
import Header from "@cloudscape-design/components/header";
import Tabs from "@cloudscape-design/components/tabs";
import { useApiClient } from "../api/client";
import type { AppConfig } from "../config";
import { useT } from "../i18n";
import { HistoryTab } from "./members/HistoryTab";
import { IdentityTab } from "./members/IdentityTab";
import { InvitationsTab } from "./members/InvitationsTab";
import { MembersTab } from "./members/MembersTab";

/** Who belongs to the organization, how they sign in, and what was done. Its owners decide that. */
export function MembersPage({ config }: { readonly config: AppConfig }) {
  const t = useT();
  const apiClient = useApiClient(config);
  if (!apiClient) return null;
  if (apiClient.organizerRole !== "Admin")
    return <Alert type="info">{t("members.owners_only")}</Alert>;
  const portalUrl = config.participantPortalUrl ?? "";
  const tabs = [
    { id: "members", content: <MembersTab apiClient={apiClient} /> },
    { id: "invitations", content: <InvitationsTab apiClient={apiClient} /> },
    { id: "identity", content: <IdentityTab apiClient={apiClient} portalUrl={portalUrl} /> },
    { id: "history", content: <HistoryTab apiClient={apiClient} /> },
  ];
  return (
    <Container
      header={
        <Header variant="h1" description={t("members.description")}>
          {t("members.title")}
        </Header>
      }
    >
      <Tabs tabs={tabs.map((tab) => ({ ...tab, label: t(`members.tab_${tab.id}`) }))} />
    </Container>
  );
}
