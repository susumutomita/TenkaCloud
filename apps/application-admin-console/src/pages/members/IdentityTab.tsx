import Alert from "@cloudscape-design/components/alert";
import Button from "@cloudscape-design/components/button";
import Checkbox from "@cloudscape-design/components/checkbox";
import FormField from "@cloudscape-design/components/form-field";
import Input from "@cloudscape-design/components/input";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { toErrorMessage } from "@tenkacloud/web-kit";
import { useCallback, useEffect, useState } from "react";
import type { ApiClient } from "../../api/client";
import {
  type IdentityProvider,
  readIdentityProvider,
  writeIdentityProvider,
} from "../../api/members-client";
import { useAttempt } from "../../hooks/useAttempt";
import { useT } from "../../i18n";

function stateOf(provider: IdentityProvider) {
  if (!provider.configured) return "members.identity_none";
  return provider.inForce ? "members.identity_in_force" : "members.identity_waiting";
}

/** How the people of this organization sign in. */
export function IdentityTab({
  apiClient,
  portalUrl,
}: {
  readonly apiClient: ApiClient;
  readonly portalUrl: string;
}) {
  const t = useT();
  const [known, setKnown] = useState<IdentityProvider | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [issuer, setIssuer] = useState("");
  const [clientId, setClientId] = useState("");
  const [secret, setSecret] = useState("");
  const [participants, setParticipants] = useState(true);

  const load = useCallback(async () => {
    try {
      const provider = await readIdentityProvider(apiClient);
      setKnown(provider);
      setFailed(null);
      if (!provider.configured) return;
      setIssuer(provider.issuer);
      setClientId(provider.clientId);
      setParticipants(provider.participants);
    } catch (cause) {
      setFailed(toErrorMessage(cause));
    }
  }, [apiClient]);
  useEffect(() => {
    void load();
  }, [load]);
  const { attempt, busy, failure } = useAttempt(load);

  const inForce = known !== null && stateOf(known) === "members.identity_in_force";
  const save = () =>
    attempt(async () => {
      await writeIdentityProvider(apiClient, {
        issuer: issuer.trim(),
        clientId: clientId.trim(),
        participants,
        ...(secret ? { clientSecret: secret } : {}),
      });
      setSecret("");
    });
  const error = failure ?? failed;

  return (
    <SpaceBetween size="m">
      {error && <Alert type="error">{error}</Alert>}
      {known && <Alert type={inForce ? "success" : "info"}>{t(stateOf(known))}</Alert>}
      <FormField label={t("members.issuer_label")} description={t("members.issuer_hint")}>
        <Input
          value={issuer}
          disabled={inForce}
          placeholder="https://login.example.com/tenant/v2.0"
          onChange={({ detail }) => setIssuer(detail.value)}
        />
      </FormField>
      <FormField label={t("members.client_id_label")}>
        <Input
          value={clientId}
          disabled={inForce}
          onChange={({ detail }) => setClientId(detail.value)}
        />
      </FormField>
      <FormField
        label={t("members.client_secret_label")}
        description={t(
          known?.configured && known.hasClientSecret
            ? "members.client_secret_kept"
            : "members.client_secret_hint",
        )}
      >
        <Input
          type="password"
          autoComplete={false}
          value={secret}
          onChange={({ detail }) => setSecret(detail.value)}
        />
      </FormField>
      <Checkbox checked={participants} onChange={({ detail }) => setParticipants(detail.checked)}>
        {t("members.participants_too")}
      </Checkbox>
      <FormField label={t("members.redirect_label")} description={t("members.redirect_hint")}>
        <SpaceBetween size="xxs">
          <code>{`${window.location.origin}/auth/callback`}</code>
          <code>{`${portalUrl}/auth/callback`}</code>
        </SpaceBetween>
      </FormField>
      <Button
        variant="primary"
        loading={busy}
        disabled={!issuer.trim() || !clientId.trim()}
        onClick={save}
      >
        {t("members.save_identity")}
      </Button>
    </SpaceBetween>
  );
}
