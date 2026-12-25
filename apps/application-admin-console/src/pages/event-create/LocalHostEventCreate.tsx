/**
 * Issue #3226: the local competition host's additions to the normal event-creation page.
 *
 * The host serves `GET /host/catalog`: the problems it can run for competitors on this
 * computer. The page keeps its normal catalog, search and team table; only these problems
 * are selectable, and the organizer is told why others are not.
 */

import Alert from "@cloudscape-design/components/alert";
import Button from "@cloudscape-design/components/button";
import { toErrorMessage } from "@tenkacloud/web-kit";
import { useCallback, useEffect, useState } from "react";
import type { ApiClient } from "../../api/client";
import type { EventLimits } from "../../config";
import type { HostProblemMetadata } from "../../data/problem-types";
import { includeHostProblems, type ProblemDetail } from "../../data/problems";
import { useT } from "../../i18n";
import type { EventProviderMode } from "./helpers";

interface HostLimits {
  readonly maxTeams: number;
  readonly maxEventJobs: number;
}
const LEGACY_LIMITS: HostLimits = { maxTeams: 40, maxEventJobs: 40 };

interface HostCatalogResponse {
  readonly warnings?: readonly string[];
  readonly limits?: HostLimits;
  readonly items: readonly {
    readonly problemId: string;
    readonly runtime: string;
    /** Clouds that its environments run in; absent for a problem that needs none. */
    readonly providers?: readonly string[];
    readonly supportsDivisions?: boolean;
    readonly content?: Pick<ProblemDetail, "description" | "learningGoals" | "i18n" | "authors">;
    /** Only for a problem that this console's build cannot contain. */
    readonly metadata?: HostProblemMetadata;
  }[];
}

export interface HostCatalog {
  readonly warnings?: readonly string[];
  /** Problem IDs the host can run; empty until loaded (nothing is selectable meanwhile). */
  readonly supported: ReadonlySet<string>;
  readonly cloud: ReadonlySet<string>;
  /** Clouds that each problem runs in, for those that need more than this host. */
  readonly providers?: ReadonlyMap<string, readonly string[]>;
  readonly coordination?: ReadonlySet<string>;
  /** Issue #3591: problems whose recovery the host can judge. */
  readonly divisions?: ReadonlySet<string>;
  readonly retry?: () => void;
  readonly error: string | null;
  readonly loading: boolean;
  readonly limits: HostLimits;
  readonly content?: ReadonlyMap<
    string,
    Pick<ProblemDetail, "description" | "learningGoals" | "i18n" | "authors">
  >;
}

const EMPTY: ReadonlySet<string> = new Set();

/** Which destinations each team needs for these problems of the host's catalog. */
export function hostProviderMode(
  catalog: HostCatalog,
  problemIds: readonly string[],
): EventProviderMode {
  const needed = problemIds.flatMap(
    (id) => catalog.providers?.get(id) ?? (catalog.cloud.has(id) ? ["aws"] : []),
  );
  const providers = [...new Set(needed)];
  if (providers.length === 0) return { kind: "local" };
  if (providers.every((provider) => provider === "aws")) return { kind: "aws" };
  return { kind: "composite", providers };
}

export function useHostCatalog(apiClient: ApiClient | null): HostCatalog {
  const [warnings, setWarnings] = useState<readonly string[]>([]);
  const [supported, setSupported] = useState<ReadonlySet<string>>(EMPTY);
  const [cloud, setCloud] = useState<ReadonlySet<string>>(EMPTY);
  const [providers, setProviders] = useState<HostCatalog["providers"]>(new Map());
  const [coordination, setCoordination] = useState<ReadonlySet<string>>(EMPTY);
  const [divisions, setDivisions] = useState<ReadonlySet<string>>(EMPTY);
  const [limits, setLimits] = useState<HostLimits>(LEGACY_LIMITS);
  const [content, setContent] = useState<HostCatalog["content"]>(new Map());
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [retryRequest, setRetryRequest] = useState<{ client: ApiClient | null } | null>(null);
  const retry = useCallback(() => setRetryRequest({ client: apiClient }), [apiClient]);
  useEffect(() => {
    // A fresh descriptor retries this client; an auth change always uses the latest client.
    const client = retryRequest?.client === apiClient ? retryRequest.client : apiClient;
    if (!client) return;
    let active = true;
    setLoading(true);
    client
      .get<HostCatalogResponse>("host/catalog")
      .then((response) => {
        if (!active) return;
        setLimits(response.limits ?? LEGACY_LIMITS);
        setWarnings(response.warnings ?? []);
        includeHostProblems(response.items.flatMap(({ metadata }) => metadata ?? []));
        setContent(
          new Map(
            response.items.flatMap((item) =>
              item.content ? [[item.problemId, item.content]] : [],
            ),
          ),
        );
        setSupported(new Set(response.items.map((item) => item.problemId)));
        setCoordination(
          new Set(
            response.items
              .filter((item) => item.runtime === "coordination")
              .map((item) => item.problemId),
          ),
        );
        setDivisions(
          new Set(
            response.items.filter((item) => item.supportsDivisions).map((item) => item.problemId),
          ),
        );
        setCloud(
          new Set(
            response.items
              .filter((item) => item.runtime === "cloudformation")
              .map((item) => item.problemId),
          ),
        );
        setProviders(
          new Map(
            response.items.flatMap((item) =>
              item.providers ? [[item.problemId, item.providers]] : [],
            ),
          ),
        );
        setError(null);
        setLoading(false);
      })
      .catch((cause: unknown) => {
        if (active) {
          setError(toErrorMessage(cause));
          setLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, [apiClient, retryRequest]);
  return {
    supported,
    cloud,
    providers,
    coordination,
    divisions,
    content,
    error,
    limits,
    loading,
    retry,
    warnings,
  };
}

function LocalHostEventCreateNotice({
  catalog,
  jobCountInvalid,
}: {
  readonly catalog: HostCatalog;
  readonly jobCountInvalid: boolean;
}) {
  const t = useT();
  return (
    <>
      {catalog.warnings?.map((warning) => (
        <Alert key={warning} type="warning">
          {warning}
        </Alert>
      ))}
      {jobCountInvalid && (
        <Alert type="error">
          {t("local_host.job_count_invalid", { max: catalog.limits.maxEventJobs })}
        </Alert>
      )}
      {catalog.error && (
        <Alert
          type="error"
          header={t("local_host.catalog_error_header")}
          action={
            catalog.retry && (
              <Button onClick={catalog.retry}>{t("event_create.accounts_reload")}</Button>
            )
          }
        >
          {catalog.error}
        </Alert>
      )}
    </>
  );
}

/** One capacity decision feeds the form and its description. */
export function eventCapacity(
  local: boolean,
  catalog: HostCatalog,
  teams: number,
  problems: number,
  cloudLimits: EventLimits | undefined,
) {
  const maxTeams = local
    ? Math.min(
        catalog.limits.maxTeams,
        Math.floor(catalog.limits.maxEventJobs / Math.max(1, problems)),
      )
    : (cloudLimits?.maxTeams ?? 0);
  const maxProblems = local
    ? Math.min(catalog.supported.size, Math.floor(catalog.limits.maxEventJobs / Math.max(1, teams)))
    : (cloudLimits?.maxProblems ?? 0);
  return {
    maxTeams,
    maxProblems,
    available: local || cloudLimits !== undefined,
    problemCountInvalid: problems > maxProblems,
    teamCountInvalid: teams < 1 || teams > maxTeams,
    jobCountInvalid: local && teams * problems > catalog.limits.maxEventJobs,
  };
}

export function EventCreateCapacityNotice({
  local,
  catalog,
  capacity,
}: {
  readonly local: boolean;
  readonly catalog: HostCatalog;
  readonly capacity: ReturnType<typeof eventCapacity>;
}) {
  const t = useT();
  return (
    <>
      {local && (
        <LocalHostEventCreateNotice catalog={catalog} jobCountInvalid={capacity.jobCountInvalid} />
      )}
      {!capacity.available && <Alert type="error">{t("event_create.limits_unavailable")}</Alert>}
      {capacity.available && capacity.problemCountInvalid && (
        <Alert type="error">
          {t("event_create.problem_count_invalid", { max: capacity.maxProblems })}
        </Alert>
      )}
    </>
  );
}

/** Translate the legacy host rejection without hiding unrelated server errors. */
export function eventCreationErrorMessage(error: unknown, coordinationLabel: string): string {
  const message = toErrorMessage(error);
  return message === "API 422: Choose at most one coordination Battle per event."
    ? coordinationLabel
    : message;
}
