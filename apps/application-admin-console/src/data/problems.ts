/**
 * 問題カタログ。`problems/` ディレクトリの metadata.json を Vite の `import.meta.glob`
 * で build 時に取り込む。問題を追加するときは `problems/<category>/<id>/{template.yaml,
 * metadata.json}` を置くだけで、本ファイルへの手作業は不要。
 *
 * 現在は静的 build-time discovery を正本として両 console の catalog を一元化する。
 */

import { LOCAL_HOST_BUILD } from "../local-host-build";
import { isLocalOnlyProblemRuntime, metadataToDetail } from "./problem-mapping";
import type { HostProblemMetadata, ProblemDetail, ProblemSummary } from "./problem-types";

// `problem-mapping.ts` also runs in the build (`catalog-projection.ts`), so it stays free of
// Vite's globs. Re-exported here so existing `from "./problems"` consumers are unaffected.
export {
  enabledNonAwsProviders,
  isExecutableProblemRuntime,
  isLocalOnlyProblemRuntime,
  isProviderSelectable,
  metadataToDetail,
  NON_AWS_SELECTABLE_PROVIDERS,
  runtimeProviders,
} from "./problem-mapping";

export type {
  ProblemCategory,
  ProblemCostEstimateSummary,
  ProblemDetail,
  ProblemMetadata,
  ProblemRuntimeSummary,
  ProblemStatus,
  ProblemSummary,
} from "./problem-types";

// `import.meta.glob` で repo root の `problems/*/*/metadata.json` を build 時 / HMR 時に
// 全件取り込む。Vite の catalog plugin が表示用の detail と cost summary に投影し、
// 未使用 metadata や YAML 本文を browser に含めない。同期 lookup は維持する。
const metadataModules = import.meta.glob<{ default: ProblemDetail }>(
  "../../../../problems/*/*/metadata.json",
  { eager: true, query: "?catalog-detail" },
);

/**
 * The problems of this console, sorted by id for a stable display order.
 *
 * [#2168] A local-only `docker/compose` problem runs on the organizer's computer, so only the
 * hosting build lists it (the host's own catalog then decides which are selectable). Reserved
 * (planned-provider) problems stay visible: the picker shows them as coming soon.
 */
export function composeCatalog(
  problems: readonly ProblemDetail[],
  includeLocalOnly: boolean,
): readonly ProblemDetail[] {
  const listed = problems.filter(
    ({ runtime }) => includeLocalOnly || !isLocalOnlyProblemRuntime(runtime),
  );
  const ids = new Set<string>();
  for (const { id } of listed) {
    if (ids.has(id)) throw new Error(`Two problems of the catalog have the id '${id}'.`);
    ids.add(id);
  }
  return listed.sort((a, b) => a.id.localeCompare(b.id));
}

export const PROBLEM_CATALOG: readonly ProblemDetail[] = composeCatalog(
  Object.values(metadataModules).map((mod) => mod.default),
  // Issue #3226: set only by vite.host.config.ts (the local competition host build).
  LOCAL_HOST_BUILD,
);

let currentCatalog = PROBLEM_CATALOG;

/** The problems this console knows now; a new list only when the host named other ones. */
export function problemCatalog(): readonly ProblemDetail[] {
  return currentCatalog;
}

/**
 * Problems that only the running host knows: an application the organizer named when starting it,
 * or another catalog than this build's. What the host says of a problem replaces this build's entry.
 */
export function includeHostProblems(metadata: readonly HostProblemMetadata[]): void {
  const named = new Set(metadata.map(({ id }) => id));
  currentCatalog = named.size
    ? [
        ...metadata.map((problem) => metadataToDetail(problem)),
        ...PROBLEM_CATALOG.filter(({ id }) => !named.has(id)),
      ].sort((a, b) => a.id.localeCompare(b.id))
    : PROBLEM_CATALOG;
}

export function findProblem(id: string): ProblemDetail | undefined {
  return currentCatalog.find((p) => p.id === id);
}

export function listProblemSummaries(
  catalog: readonly ProblemDetail[] = currentCatalog,
): readonly ProblemSummary[] {
  return catalog.map((p) => ({
    ...(p.i18n ? { i18n: p.i18n } : {}),
    id: p.id,
    name: p.name,
    category: p.category,
    status: p.status,
    shortDescription: p.shortDescription,
    difficulty: p.difficulty,
    estimatedDuration: p.estimatedDuration,
    tags: p.tags,
    runtime: p.runtime,
    // region / scoring 系は ProblemSummary でも optional。 現状 catalog の全 problem が
    // region と scoring を宣言するため omit 分岐 (= 未宣言 problem) は実データで到達しない
    // (= 将来 problem 用に保持)。 mapping 本体の分岐網羅は metadataToDetail のユニットテストで担保済。
    /* v8 ignore start */
    ...(p.defaultRegion ? { defaultRegion: p.defaultRegion } : {}),
    ...(p.supportedRegions ? { supportedRegions: p.supportedRegions } : {}),
    ...(p.scoringKind ? { scoringKind: p.scoringKind } : {}),
    ...(p.costEstimate ? { costEstimate: p.costEstimate } : {}),
    /* v8 ignore stop */
  }));
}

/**
 * 問題の deploy 先 cloud の表示名。brand 名なので locale 非依存。
 * 未知 provider は raw 値をそのまま出す (= 新 provider 追加時の安全側 fallback)。
 */
export const PROVIDER_LABEL: Record<string, string> = {
  aws: "AWS",
  sakura: "Sakura Cloud",
  azure: "Azure",
  gcp: "Google Cloud",
};
