import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import ColumnLayout from "@cloudscape-design/components/column-layout";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import Header from "@cloudscape-design/components/header";
import Modal from "@cloudscape-design/components/modal";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { useState } from "react";
import type { CreateCompetitorAccountResponse } from "../../api/competitor-accounts-client";
import { CopyableField } from "../../components/CopyableField";
import { useT } from "../../i18n";
import {
  COMPETITOR_ACCOUNT_ONBOARDING_URL,
  COMPETITOR_BOOTSTRAP_TEMPLATE_URL,
} from "../../lib/competitor-bootstrap";
import { SimulatorConnectionNotice } from "./SimulatorConnectionNotice";

/** How long the "Copied" confirmation stays lit after copying the full payload. */
const COPIED_FEEDBACK_RESET_MS = 2_000;

interface SecretRevealModalProps {
  secret: CreateCompetitorAccountResponse | null;
  onDismiss: () => void;
}

export function SecretRevealModal({ secret, onDismiss }: SecretRevealModalProps) {
  const t = useT();
  const [allCopied, setAllCopied] = useState(false);
  if (!secret) return null;
  if (secret.simulator)
    return (
      <Modal
        visible
        onDismiss={onDismiss}
        header={t("competitor_accounts.simulator_header")}
        footer={
          <Box float="right">
            <Button variant="primary" onClick={onDismiss}>
              {t("competitor_accounts.secret_modal_close")}
            </Button>
          </Box>
        }
      >
        <SimulatorConnectionNotice simulator={secret.simulator} />
      </Modal>
    );
  if (!secret.externalId)
    return (
      <Modal
        visible
        onDismiss={onDismiss}
        header={t("competitor_accounts.secret_modal_header")}
        footer={
          <Box float="right">
            <Button onClick={onDismiss}>{t("competitor_accounts.secret_modal_close")}</Button>
          </Box>
        }
      >
        <Alert type="error">{t("competitor_accounts.secret_missing")}</Alert>
      </Modal>
    );
  const payload = [
    "TenkaCloud competitor bootstrap",
    `TenkaCloudAccountId: ${secret.tenkaCloudAccountId}`,
    `ExternalId: ${secret.externalId}`,
    `RoleName: ${secret.competitorRoleName}`,
    `Download competitor-bootstrap.yaml: ${COMPETITOR_BOOTSTRAP_TEMPLATE_URL}`,
    `Organizations StackSets or individual-account setup: ${COMPETITOR_ACCOUNT_ONBOARDING_URL}`,
    "Use the same template and all 3 parameters. Deploy the bootstrap in only one region per account; IAM roles are global.",
    "Without Organizations, create the stack manually in each competitor AWS account. After either setup path, ask the organizer to verify the roles.",
  ].join("\n");
  const onCopyAll = async () => {
    await navigator.clipboard.writeText(payload);
    setAllCopied(true);
    setTimeout(() => setAllCopied(false), COPIED_FEEDBACK_RESET_MS);
  };
  return (
    <Modal
      visible
      onDismiss={onDismiss}
      header={t("competitor_accounts.secret_modal_header")}
      footer={
        <Box float="right">
          <Button variant="primary" onClick={onDismiss}>
            {t("competitor_accounts.secret_modal_close")}
          </Button>
        </Box>
      }
    >
      <SpaceBetween size="m">
        <Alert type="warning" header={t("competitor_accounts.host_secret_warning_header")}>
          {t("competitor_accounts.host_secret_warning_body")}
        </Alert>
        <SpaceBetween size="s">
          <Header variant="h3">{t("competitor_accounts.secret_modal_copy_header")}</Header>
          <Button
            iconName={allCopied ? "status-positive" : "copy"}
            onClick={() => void onCopyAll()}
          >
            {t(
              allCopied
                ? "competitor_accounts.secret_modal_copy_done"
                : "competitor_accounts.host_secret_copy_all",
            )}
          </Button>
        </SpaceBetween>
        <div>
          <Box variant="awsui-key-label">{t("competitor_accounts.secret_modal_steps_header")}</Box>
          <ol>
            <li>{t("competitor_accounts.host_secret_step_1")}</li>
            <li>{t("competitor_accounts.secret_modal_step_2")}</li>
          </ol>
        </div>
        <ExpandableSection
          headerText={t("competitor_accounts.secret_modal_manual_header")}
          variant="container"
        >
          <SpaceBetween size="m">
            <ColumnLayout columns={1} variant="text-grid">
              <div>
                <Box variant="awsui-key-label">
                  TenkaCloud Account ID (= CFn Parameter <code>TenkaCloudAccountId</code>)
                </Box>
                <CopyableField
                  value={secret.tenkaCloudAccountId}
                  ariaLabel="Copy TenkaCloudAccountId"
                />
              </div>
              <div>
                <Box variant="awsui-key-label">
                  ExternalId (= CFn Parameter <code>ExternalId</code>)
                </Box>
                <CopyableField value={secret.externalId} ariaLabel="Copy ExternalId" />
              </div>
              <div>
                <Box variant="awsui-key-label">
                  Competitor Role Name (= CFn Parameter <code>RoleName</code>)
                </Box>
                <CopyableField value={secret.competitorRoleName} ariaLabel="Copy RoleName" />
              </div>
              <div>
                <Box variant="awsui-key-label">
                  {t("competitor_accounts.secret_modal_template_label")}
                </Box>
                <a
                  href={COMPETITOR_BOOTSTRAP_TEMPLATE_URL}
                  target="_blank"
                  rel="noreferrer noopener"
                >
                  competitor-bootstrap.yaml (raw)
                </a>
              </div>
            </ColumnLayout>
            <Box variant="small" color="text-status-inactive">
              {t("competitor_accounts.secret_modal_manual_hint")}
            </Box>
          </SpaceBetween>
        </ExpandableSection>
      </SpaceBetween>
    </Modal>
  );
}
