import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import { toErrorMessage } from "@tenkacloud/web-kit";
import { useCallback, useEffect, useState } from "react";
import type { ApiClient } from "../../api/client";
import { type HistoryEntry, readHistory } from "../../api/members-client";
import { useLang, useT } from "../../i18n";
import { formatDateTime } from "../../lib/format";

/** Who did what, latest first. */
export function HistoryTab({ apiClient }: { readonly apiClient: ApiClient }) {
  const t = useT();
  const lang = useLang();
  const [items, setItems] = useState<readonly HistoryEntry[]>([]);
  const [earlier, setEarlier] = useState<number | undefined>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(
    async (before?: number) => {
      setLoading(true);
      try {
        const page = await readHistory(apiClient, before);
        setItems((known) => (before === undefined ? page.items : [...known, ...page.items]));
        setEarlier(page.before);
        setError(null);
      } catch (cause) {
        setError(toErrorMessage(cause));
      } finally {
        setLoading(false);
      }
    },
    [apiClient],
  );
  useEffect(() => {
    void load();
  }, [load]);

  return (
    <SpaceBetween size="m">
      {error && <Alert type="error">{error}</Alert>}
      <Table
        variant="embedded"
        wrapLines
        loading={loading && items.length === 0}
        items={[...items]}
        columnDefinitions={[
          {
            id: "at",
            header: t("members.col_at"),
            cell: (entry) => formatDateTime(entry.at, lang),
          },
          {
            id: "actor",
            header: t("members.col_actor"),
            cell: (entry) => <code>{entry.actor}</code>,
          },
          {
            id: "action",
            header: t("members.col_operation"),
            cell: (entry) => <code>{entry.action}</code>,
          },
          {
            id: "target",
            header: t("members.col_target"),
            cell: (entry) => <code>{entry.target}</code>,
          },
          {
            id: "until",
            header: t("members.col_cloud_access"),
            cell: (entry) => entry.cloudAccessUntil && formatDateTime(entry.cloudAccessUntil, lang),
          },
        ]}
        empty={<Box>{t("members.history_empty")}</Box>}
      />
      {earlier !== undefined && (
        <Button loading={loading} onClick={() => void load(earlier)}>
          {t("members.history_earlier")}
        </Button>
      )}
    </SpaceBetween>
  );
}
