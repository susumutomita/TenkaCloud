import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import Container from "@cloudscape-design/components/container";
import Header from "@cloudscape-design/components/header";
import Modal from "@cloudscape-design/components/modal";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { toErrorMessage } from "@tenkacloud/web-kit";
import { useState } from "react";
import type { ApiClient } from "../../api/client";
import { type EventDetail, restartBattle } from "../../api/events-client";
import { findProblem } from "../../data/problems";
import { isEffectivelyEnded } from "../../lib/effective-event-status";

type Translate = (key: string, params?: Readonly<Record<string, string | number>>) => string;

/** Starts the event's Battle over. Shown only while there is a match that can be played again. */
export function BattleRestartPanel({
  apiClient,
  canMutateTenant,
  detail,
  onRestarted,
  t,
}: {
  readonly apiClient: ApiClient | null;
  readonly canMutateTenant: boolean;
  readonly detail: EventDetail;
  readonly onRestarted: () => void;
  readonly t: Translate;
}) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<{ readonly error?: string } | null>(null);
  const battle = detail.problems.find(
    ({ problemId }) =>
      findProblem(problemId)?.coordination === true &&
      detail.deploymentsByProblem[problemId]?.some((job) => job.status === "COMPLETE"),
  );
  const over = isEffectivelyEnded({
    status: detail.status,
    startsAt: detail.startsAt ?? null,
    endsAt: detail.endsAt ?? null,
  });
  if (!apiClient || !battle || over) return null;
  const restart = async () => {
    setAsking(false);
    setBusy(true);
    setOutcome(null);
    try {
      await restartBattle(apiClient, detail.eventId, battle.problemId);
      setOutcome({});
      onRestarted();
    } catch (error) {
      setOutcome({ error: toErrorMessage(error) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Container
      header={
        <Header
          variant="h2"
          description={t("event_detail.battle_restart_description")}
          actions={
            <Button disabled={!canMutateTenant} loading={busy} onClick={() => setAsking(true)}>
              {t("event_detail.battle_restart")}
            </Button>
          }
        >
          {t("event_detail.battle_restart_header")}
        </Header>
      }
    >
      {outcome?.error && <Alert type="error">{outcome.error}</Alert>}
      {outcome && !outcome.error && (
        <Alert type="success">{t("event_detail.battle_restart_done")}</Alert>
      )}
      <Modal
        visible={asking}
        header={t("event_detail.battle_restart_confirm_header")}
        onDismiss={() => setAsking(false)}
        footer={
          <Box float="right">
            <SpaceBetween direction="horizontal" size="xs">
              <Button onClick={() => setAsking(false)}>{t("event_detail.modal_cancel")}</Button>
              <Button variant="primary" onClick={() => void restart()}>
                {t("event_detail.battle_restart_confirm")}
              </Button>
            </SpaceBetween>
          </Box>
        }
      >
        {t("event_detail.battle_restart_confirm_body")}
      </Modal>
    </Container>
  );
}
