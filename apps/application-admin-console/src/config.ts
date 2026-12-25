import { resolveFeatureFlags } from "@tenkacloud/web-kit";
import { type AppFeatures, FEATURE_REGISTRY } from "./features";
import { LOCAL_HOST_BUILD } from "./local-host-build";

export interface AppConfig {
  /**
   * `"local-host"` は主催者画面の本体 (Issue #3226)。 `tenkacloud` の実行ファイルと共有サービスが
   * 同じ build を配り、 API は同一 origin の `/api`。 `"demo"` は LP が公開する見本 (Issue #1954) で、
   * API を呼ばず `demo-client.ts` の fixture だけで動く。 どちらになるかは build で決まる。
   */
  readonly mode: "demo" | "local-host";
  /** イベント報告書に主催者として出す名前。 */
  readonly tenantName: string;
  /** API の base URL (末尾スラッシュなし)。 */
  readonly apiBaseUrl: string;
  /** 参加者画面の URL。招待リンクと「この大会の参加者画面」の案内に使う。 */
  readonly participantPortalUrl?: string;
  /**
   * A service that several organizations share: people sign in with their organization's identity
   * provider, and with keys only where `keys` says so.
   */
  readonly organizations?: { readonly keys: boolean };
  /** Configured host AWS region; absent when local hosting runs only Docker/Battle. */
  readonly hostAwsRegion?: string;
  /**
   * Resolved feature flags. The registry (src/features.ts) holds defaults, and the host says which
   * of them it provides. Access as `config.features?.<key>` — unknown keys are a compile error.
   * loadConfig always populates it; optional only so test fixtures can omit it (absent → every flag
   * reads OFF, fail-safe).
   */
  readonly features?: AppFeatures;
}

/** Issue #3226: 見本ではなく、実際の大会を動かしているか。 */
export function isLocalHost(config: Pick<AppConfig, "mode">): boolean {
  return config.mode === "local-host";
}

/** 見本の設定。 apiBaseUrl は到達不能なダミーで、 誤って呼び出しても外部に出ない。 */
function demoConfig(env: Record<string, string | undefined>): AppConfig {
  return {
    mode: "demo",
    tenantName: "Demo competition",
    apiBaseUrl: "https://demo.invalid",
    features: resolveFeatureFlags(FEATURE_REGISTRY, undefined),
    // 参加者 demo (participant-portal) への hand-off 先。 per-team の招待リンク
    // (EventTeamsPanel) とバナーの「参加者として見る」導線が使う。 ホスティング時は
    // VITE_DEMO_PARTICIPANT_URL で上書き、 指定が無ければ participant-portal の `/portal-demo/`。
    participantPortalUrl: env.VITE_DEMO_PARTICIPANT_URL ?? "/portal-demo",
  };
}

/**
 * Issue #3226: the local hosting build's configuration. It is served by the host process from
 * the same origin, carries no credential, and must describe exactly this origin's API: anything
 * else is a boot error, never a fallback to the demo.
 */
async function loadLocalHostConfig(): Promise<AppConfig> {
  const origin = window.location.origin;
  const response = await fetch("/runtime-config.json", { cache: "no-store" });
  if (!response.ok) throw new Error("Local hosting configuration is unavailable.");
  const runtime = (await response.json()) as {
    mode?: unknown;
    role?: unknown;
    apiBaseUrl?: unknown;
    participantPortalUrl?: unknown;
    awsRegion?: unknown;
    organizations?: unknown;
    keys?: unknown;
    otherClouds?: unknown;
  };
  if (
    runtime.mode !== "local-host" ||
    runtime.role !== "admin" ||
    runtime.apiBaseUrl !== `${origin}/api` ||
    typeof runtime.participantPortalUrl !== "string" ||
    !/^https?:\/\/[^/]+$/u.test(runtime.participantPortalUrl)
  )
    throw new Error("Invalid local hosting configuration. No demo fallback is permitted.");
  return {
    mode: "local-host",
    apiBaseUrl: runtime.apiBaseUrl,
    tenantName: "Local competition",
    participantPortalUrl: runtime.participantPortalUrl,
    ...(typeof runtime.awsRegion === "string" &&
    /^[a-z]{2}(?:-gov)?-[a-z]+-\d$/u.test(runtime.awsRegion)
      ? { hostAwsRegion: runtime.awsRegion }
      : {}),
    ...(runtime.organizations === true ? { organizations: { keys: runtime.keys !== false } } : {}),
    features: resolveFeatureFlags(FEATURE_REGISTRY, {
      nonAwsRuntime: runtime.otherClouds === true,
      redTeam: true,
      challengePrerequisiteGate: false,
    }),
  };
}

export async function loadConfig(
  env: Record<string, string | undefined> = import.meta.env,
  build: { readonly localHostBuild: boolean } = { localHostBuild: LOCAL_HOST_BUILD },
): Promise<AppConfig> {
  // Set only by vite.host.config.ts; the demo build never reads the host API.
  return build.localHostBuild ? loadLocalHostConfig() : demoConfig(env);
}
