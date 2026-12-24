import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import FormField from "@cloudscape-design/components/form-field";
import Modal from "@cloudscape-design/components/modal";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Textarea from "@cloudscape-design/components/textarea";
import { toErrorMessage } from "@tenkacloud/web-kit";
import { useState } from "react";
import {
  DIVISION_INSTRUCTION_MAX_LENGTH,
  type DivisionInstructionView,
  PortalValidationError,
  sendDivisionInstruction,
} from "../api/portal-client";
import { useI18n, useT } from "../i18n";

type TFn = ReturnType<typeof useT>;

function describeSendError(err: unknown, t: TFn): string {
  if (err instanceof PortalValidationError) {
    switch (err.errorCode) {
      case "instruction_closed":
        return t("division.instruction_error_closed");
      case "instruction_already_sent":
        return t("division.instruction_error_sent");
      case "invalid_instruction":
        return t("division.instruction_error_invalid");
    }
  }
  return toErrorMessage(err);
}

function SentInstruction({ instruction }: { readonly instruction: DivisionInstructionView }) {
  const { locale, t } = useI18n();
  if (!instruction.sentAt) return <Box>{t("division.instruction_missed")}</Box>;
  const time = new Date(instruction.sentAt).toLocaleString(locale === "ja" ? "ja-JP" : "en-US");
  return (
    <SpaceBetween size="xs">
      <Box color="text-status-success">{t("division.instruction_sent_at", { time })}</Box>
      {instruction.text === undefined ? (
        <Box>{t("division.instruction_hidden")}</Box>
      ) : (
        <div style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{instruction.text}</div>
      )}
    </SpaceBetween>
  );
}

/**
 * Issue #3591: AI のみの部門で、人が開始前に 1 回だけ送る指示。送った後は取り消せないので、
 * 送信の前に必ず確認を挟む。受け付けるかどうかはサーバーが決める。
 */
export function DivisionInstruction({
  apiBaseUrl,
  sessionToken,
  instruction: current,
  canSend,
  onChanged,
}: {
  readonly apiBaseUrl: string;
  readonly sessionToken: string;
  readonly instruction: DivisionInstructionView;
  /** AI エージェントのキーでサインインしている間は、送る側の案内を出さない。 */
  readonly canSend: boolean;
  readonly onChanged: () => Promise<void>;
}) {
  const t = useT();
  const [text, setText] = useState("");
  const [confirming, setConfirming] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string>();
  const [sent, setSent] = useState<DivisionInstructionView>();
  // 送信の応答は、次の再取得が失敗しても送信済みと分かるように残す。
  const instruction = current.sentAt ? current : (sent ?? current);

  const body = text.trim();
  const tooLong = body.length > DIVISION_INSTRUCTION_MAX_LENGTH;

  const send = async () => {
    setSending(true);
    setError(undefined);
    try {
      const view = await sendDivisionInstruction(apiBaseUrl, sessionToken, body);
      setSent(view.instruction);
    } catch (err) {
      setError(describeSendError(err, t));
    } finally {
      setSending(false);
      setConfirming(false);
    }
    // 失敗したときも読み直す。応答だけが届かず、送信は済んでいる場合がある。
    await onChanged();
  };

  if (!instruction.open) {
    return (
      <SpaceBetween size="s">
        {error && !instruction.sentAt && <Alert type="error">{error}</Alert>}
        {canSend || instruction.sentAt ? (
          <SentInstruction instruction={instruction} />
        ) : (
          <Box>{t("division.instruction_none")}</Box>
        )}
      </SpaceBetween>
    );
  }

  return (
    <SpaceBetween size="s">
      {error && <Alert type="error">{error}</Alert>}
      <FormField
        stretch
        label={t("division.instruction_label")}
        description={t("division.instruction_hint")}
        constraintText={t("division.instruction_count", {
          count: body.length,
          max: DIVISION_INSTRUCTION_MAX_LENGTH,
        })}
        {...(tooLong ? { errorText: t("division.instruction_error_invalid") } : {})}
      >
        <Textarea
          value={text}
          rows={8}
          disabled={sending}
          onChange={({ detail }) => setText(detail.value)}
        />
      </FormField>
      <Button
        variant="primary"
        disabled={body.length === 0 || tooLong}
        onClick={() => setConfirming(true)}
      >
        {t("division.instruction_send")}
      </Button>
      <Modal
        visible={confirming}
        onDismiss={() => setConfirming(false)}
        header={t("division.instruction_confirm_header")}
        footer={
          <Box float="right">
            <SpaceBetween direction="horizontal" size="xs">
              <Button variant="link" disabled={sending} onClick={() => setConfirming(false)}>
                {t("division.instruction_cancel")}
              </Button>
              <Button variant="primary" loading={sending} onClick={() => void send()}>
                {t("division.instruction_confirm_send")}
              </Button>
            </SpaceBetween>
          </Box>
        }
      >
        <SpaceBetween size="s">
          <Alert type="warning">{t("division.instruction_confirm_body")}</Alert>
          <div
            style={{
              whiteSpace: "pre-wrap",
              overflowWrap: "anywhere",
              maxHeight: "40vh",
              overflowY: "auto",
            }}
          >
            {body}
          </div>
        </SpaceBetween>
      </Modal>
    </SpaceBetween>
  );
}
