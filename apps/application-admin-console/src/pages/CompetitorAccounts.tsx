import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import Header from "@cloudscape-design/components/header";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Spinner from "@cloudscape-design/components/spinner";
import { useState } from "react";
import type {
  BulkCreateCompetitorAccountsResponse,
  CompetitorAccountSummary,
  CreateCompetitorAccountResponse,
} from "../api/competitor-accounts-client";
import { competitorAccountKey } from "../api/competitor-accounts-client";
import { FriendlyErrorAlert } from "../components/FriendlyErrorAlert";
import type { AppConfig } from "../config";
import { useT } from "../i18n";
import { COMPETITOR_ACCOUNT_ONBOARDING_URL } from "../lib/competitor-bootstrap";
import { BulkImportModal } from "./competitor-accounts/BulkImportModal";
import { CloudConnectionModal } from "./competitor-accounts/CloudConnectionModal";
import { CompetitorAccountDeleteModal } from "./competitor-accounts/CompetitorAccountDeleteModal";
import { CompetitorAccountsTable } from "./competitor-accounts/CompetitorAccountsTable";
import { SecretRevealModal } from "./competitor-accounts/SecretRevealModal";
import { SimulatorConnectionNotice } from "./competitor-accounts/SimulatorConnectionNotice";
import { useCompetitorAccounts } from "./competitor-accounts/useCompetitorAccounts";

export function CompetitorAccountsPage({ config }: { config: AppConfig }) {
  const t = useT();
  const {
    items,
    simulator,
    authorities,
    error,
    verifyInFlight,
    deleteInFlight,
    canMutateTenant,
    verifyAllProgress,
    reload,
    verify,
    verifyAll,
    remove,
  } = useCompetitorAccounts(config);
  const [addModalVisible, setAddModalVisible] = useState(false);
  const [bulkModalVisible, setBulkModalVisible] = useState(false);
  // 一括登録が 1 件でも作ったときに操作者へ渡す 3 値。 結果表を読み終えて modal を
  // 閉じた時点で出す (= 2 枚の modal を重ねない)。
  const [pendingBulkSecret, setPendingBulkSecret] =
    useState<CreateCompetitorAccountResponse | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<CompetitorAccountSummary | null>(null);
  const [showSecret, setShowSecret] = useState<CreateCompetitorAccountResponse | null>(null);

  const handleConfirmDelete = async () => {
    if (!canMutateTenant || !deleteTarget) return;
    const target = deleteTarget;
    await remove(competitorAccountKey(target));
    setDeleteTarget(null);
  };

  const authorityNotice = authorities ? (
    <Alert type="info">
      Simulator authority:{" "}
      {authorities.map((entry) => `${entry.authorityId} / ${entry.generation}`).join(", ")}
    </Alert>
  ) : undefined;
  if (!items && !error) {
    return (
      <Box textAlign="center" padding="l">
        <Spinner /> {t("competitor_accounts.loading_spinner")}
      </Box>
    );
  }

  return (
    <SpaceBetween size="l">
      <Header
        variant="h1"
        description={t("competitor_accounts.host_description")}
        actions={
          <SpaceBetween direction="horizontal" size="xs">
            <Button
              variant="primary"
              disabled={!canMutateTenant}
              onClick={() => setAddModalVisible(true)}
            >
              {t("competitor_accounts.add_button")}
            </Button>
          </SpaceBetween>
        }
      >
        {t("competitor_accounts.title")}
      </Header>

      {error && <FriendlyErrorAlert error={error} />}

      <ExpandableSection defaultExpanded headerText={t("cloud_connections.aws_accounts")}>
        <SpaceBetween size="m">
          <Button
            disabled={!canMutateTenant || !!simulator || !!authorities}
            onClick={() => setBulkModalVisible(true)}
          >
            {t("competitor_accounts.bulk_button")}
          </Button>
          {authorityNotice ??
            (simulator ? (
              <SimulatorConnectionNotice simulator={simulator} />
            ) : (
              <Alert type="info" header={t("competitor_accounts.host_bootstrap_header")}>
                <SpaceBetween size="xs">
                  {t("competitor_accounts.host_bootstrap_info")}
                  <a
                    href={COMPETITOR_ACCOUNT_ONBOARDING_URL}
                    target="_blank"
                    rel="noreferrer noopener"
                  >
                    {t("competitor_accounts.bootstrap_guide_link")}
                  </a>
                </SpaceBetween>
              </Alert>
            ))}

          <CompetitorAccountsTable
            items={items ?? []}
            verifyInFlight={verifyInFlight}
            verifyAllProgress={verifyAllProgress}
            canMutateTenant={canMutateTenant}
            onVerify={(awsAccountId) => void verify(awsAccountId)}
            onVerifyAll={() => void verifyAll()}
            onRequestDelete={setDeleteTarget}
            onAdd={() => setAddModalVisible(true)}
          />
        </SpaceBetween>
      </ExpandableSection>

      {addModalVisible && (
        <CloudConnectionModal
          config={config}
          simulator={simulator}
          authorities={authorities}
          onDismiss={() => setAddModalVisible(false)}
          onSuccess={(res) => {
            setAddModalVisible(false);
            if (!authorities) setShowSecret(simulator ? { ...res, simulator } : res);
            void reload();
          }}
        />
      )}

      <BulkImportModal
        config={config}
        visible={bulkModalVisible}
        onDismiss={() => {
          setBulkModalVisible(false);
          // 結果表を閉じたあとで、 競技者に渡す 3 値を既存の共有 modal で出す。
          // ExternalId / TenkaCloudAccountId / RoleName は組織で 1 組の値なので、
          // 何件登録しても配る内容は 1 組で足りる。
          if (pendingBulkSecret) {
            setShowSecret(pendingBulkSecret);
            setPendingBulkSecret(null);
          }
        }}
        onCompleted={(res: BulkCreateCompetitorAccountsResponse, competitorRoleName: string) => {
          // modal は結果表を出したまま残す (= どの行が入ったかを閉じる前に読ませる)。
          // 一覧だけ先に更新しておく。
          void reload();
          if (!res.externalId) return;
          setPendingBulkSecret({
            awsAccountId: "",
            region: "",
            competitorRoleName,
            verified: false,
            createdAt: "",
            updatedAt: "",
            externalId: res.externalId,
            tenkaCloudAccountId: res.tenkaCloudAccountId,
            simulator: res.simulator ?? simulator,
          });
        }}
      />

      <SecretRevealModal secret={showSecret} onDismiss={() => setShowSecret(null)} />

      <CompetitorAccountDeleteModal
        target={deleteTarget}
        inFlight={deleteInFlight}
        canMutateTenant={canMutateTenant}
        onDismiss={() => setDeleteTarget(null)}
        onConfirm={() => void handleConfirmDelete()}
      />
    </SpaceBetween>
  );
}
