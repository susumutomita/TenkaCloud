import { z } from "zod";

/**
 * Participant Portal の runtime config。
 *
 * production では CloudFront 同ドメインの `/runtime-config.json` に書かれる。
 * dev では fallback で固定値を使う (実 API 呼び出しはできない、UI 確認用)。
 *
 * `apiBaseUrl` は portal backend (Lambda Function URL) への base URL。
 * `eventTitle` は TopBar / Home に表示される現在のイベント名。
 * `mode` は backend 連携モード。`"dev-mock"` はフロント単体動作 (mock auth が有効)。
 *   `"backend"` は本物の backend API を呼ぶ。runtime-config の値が優先、なければ
 *   開発中のみ fallback で `"dev-mock"` 扱い。本番では設定不備を起動エラーにする。
 * `cloudMode` は実際に問題環境を作る provider execution mode。frontend はこれを見て
 * offline/mock/local の警告 UI を出すが、認証 skip には使わない。
 */
export type AppMode = "dev-mock" | "backend";
export type CloudMode = "real" | "mock" | "local";

/**
 * 講座トラック (週・章順の自習経路) を出すモードか。
 *
 * Issue #2786 では「track 未設定なら空状態を出すだけ」という理由で常時表示にしていたが、
 * それは空かどうかの話で、誰に向けた画面かの話ではなかった。LP から辿れる公開デモは
 * `cloudMode === "mock"` で動くため、AC26 を受講していない人が最初に触る画面に講座前提の
 * 学習経路が並んでいた。
 *
 * 自習用の `local` と明示的な学習設定で有効にする。ローカル開催の競技画面は
 * `cloudMode: "real"` を使い、この capability を有効にしない。
 * この capability は provider / 認証 mode とは独立し、cloud と公開 demo でも既定で無効。
 *
 * nav と route の両方がこれを見る。link を隠すだけでは URL が生きたままになり、共有された
 * `/course-tracks` を踏めば同じ画面に着く。
 */
export function showsCourseTracks(cloudMode: CloudMode, courseTracksEnabled = false): boolean {
  return cloudMode === "local" || courseTracksEnabled === true;
}

/**
 * AWS-only features (Console handoff, Tools > SSO Credentials). Local hosting keeps
 * `cloudMode: "real"` for the full competition portal. Its runtime config enables AWS
 * only when the host has a cloud engine.
 */
export function hasAwsFeatures(config: Pick<AppConfig, "cloudMode" | "hasAws">): boolean {
  return config.cloudMode !== "local" && config.hasAws !== false;
}

export interface AppConfig {
  /** Hosting uses the pinned runtime credits, including an absent authors field. */
  readonly problemAuthorsSource?: "runtime";
  /** Only the local host serves published Web sessions that logout must revoke. */
  readonly publicWebSessions?: boolean;
  /**
   * A service that several organizations share: people sign in with their organization's identity
   * provider, and with a team's key only where `keys` says so.
   */
  readonly organizations?: { readonly keys: boolean };
  /** How long somebody without an invitation can play alone, where the service offers that. */
  readonly practiceMinutes?: number;
  readonly apiBaseUrl: string;
  readonly eventTitle: string;
  readonly eventRegion: string;
  readonly mode: AppMode;
  readonly cloudMode: CloudMode;
  /** Explicit learning entry point; competition hosting does not enable it by default. */
  readonly courseTracksEnabled?: boolean;
  /**
   * Random login key of a self-study session, present only in generated local runtime config.
   * The file is public to whoever can open the portal, so `loadConfig` refuses it off loopback.
   */
  readonly localTeamLoginKey?: string;
  /**
   * Issue #1420: team credential を使って参加者間 coordination dispatcher を呼び出す
   * 専用 Lambda の Function URL。coordination が無効な場合や旧 deploy で未配線の場合は undefined。
   * portal slot は coordination-client 経由で呼び出す。
   */
  readonly coordinationApiUrl?: string;
  /** False when the host has no cloud engine. Absent means true for legacy hosting configurations. */
  readonly hasAws?: boolean;
  /** Omitted preserves legacy/local endpoints; false means this host does not serve them. */
  readonly notificationsEnabled?: boolean;
  readonly scoreTimelineEnabled?: boolean;
}

interface RuntimeConfig {
  readonly hasAws?: unknown;
  readonly notificationsEnabled?: unknown;
  readonly scoreTimelineEnabled?: unknown;
  readonly apiBaseUrl?: string;
  readonly eventTitle?: string;
  readonly eventRegion?: string;
  readonly mode?: AppMode;
  readonly cloudMode?: CloudMode;
  readonly localTeamLoginKey?: string;
  readonly coordinationApiUrl?: string;
}

const ProductionRuntimeConfigSchema = z.object({
  mode: z.enum(["dev-mock", "backend"]),
  apiBaseUrl: z.string().min(1).optional(),
  eventTitle: z.string().optional(),
  eventRegion: z.string().optional(),
  cloudMode: z.enum(["real", "mock", "local"]).optional(),
  localTeamLoginKey: z.string().optional(),
  coordinationApiUrl: z.string().optional(),
  hasAws: z.unknown().optional(),
  notificationsEnabled: z.unknown().optional(),
  scoreTimelineEnabled: z.unknown().optional(),
});

function readRuntimeConfig(value: unknown): RuntimeConfig {
  if (!import.meta.env.PROD) return value as RuntimeConfig;
  const runtime = ProductionRuntimeConfigSchema.parse(value);
  if (runtime.mode === "backend" && !runtime.apiBaseUrl)
    throw new Error("Missing backend API URL.");
  return runtime;
}

function unavailableConfig(): AppConfig {
  if (import.meta.env.PROD)
    throw new Error(
      "Participant runtime configuration is missing or invalid. Check runtime-config.json.",
    );
  return DEV_FALLBACK;
}

const DEV_FALLBACK: AppConfig = {
  apiBaseUrl: "http://localhost:3199/dev-mock",
  eventTitle: "TenkaCloud Battle Demo",
  eventRegion: "ap-northeast-1",
  mode: "dev-mock",
  cloudMode: "mock",
};

/**
 * Issue #871: backend mode で apiBaseUrl が tampered で attacker URL を指すと、 portal が
 * teamLoginKey (= bearer) を attacker に送ってしまう。 backend mode のときは HTTPS を強制
 * (= dev-mock mode では localhost http を許容)。
 */
function isHttpsUrl(value: string): boolean {
  try {
    return new URL(value).protocol === "https:";
  } catch {
    return false;
  }
}

function isLoopbackHostname(hostname: string): boolean {
  return hostname === "localhost" || hostname === "127.0.0.1" || hostname === "[::1]";
}

/**
 * Issue #1975: local self-paced mode は backend を `http://127.0.0.1:<port>` (loopback) で
 * 立てる。 #871 の HTTPS 強制は teamLoginKey を attacker URL に漏らさないためだが、 loopback
 * は同一マシン内で外部に出ないため bearer 漏洩経路にならない。 よって backend mode でも
 * loopback http だけは例外的に許容する (localhost / 127.0.0.1 / [::1])。
 */
function isLoopbackHttpUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" && isLoopbackHostname(url.hostname);
  } catch {
    return false;
  }
}

function allowedApiUrl(mode: AppMode, value: string): boolean {
  return mode !== "backend" || !value || isHttpsUrl(value) || isLoopbackHttpUrl(value);
}

/**
 * Issue #3529: 自習用のログインキーは平文で配信されるため、この端末の外から読める portal では
 * 起動しない。キーだけ無視して起動すると、漏れていることに誰も気付けない。
 */
function exposesLocalLoginKey(runtime: RuntimeConfig, apiBaseUrl: string): boolean {
  if (!runtime.localTeamLoginKey) return false;
  return !isLoopbackHostname(window.location.hostname) || !isLoopbackHttpUrl(apiBaseUrl);
}

function isCloudMode(value: unknown): value is CloudMode {
  return value === "real" || value === "mock" || value === "local";
}

function advertisedCapability(value: unknown): boolean | undefined {
  return value === undefined ? undefined : value === true;
}

function defaultCloudMode(mode: AppMode): CloudMode {
  return mode === "backend" ? "real" : "mock";
}

export async function loadConfig(): Promise<AppConfig> {
  try {
    // GitHub Pages の sub-path 配信 (= `/TenkaCloud/portal-demo/` 等) でも 正しく
    // runtime-config.json を引けるよう、 Vite の `BASE_URL` (= build 時の `--base`) を
    // prefix にする。 root 配信 (= CloudFront) では `BASE_URL = "/"` なので従来通り
    // `/runtime-config.json` を引く。
    const res = await fetch(`${import.meta.env.BASE_URL}runtime-config.json`, {
      cache: "no-store",
    });
    if (!res.ok) {
      // Missing production configuration must reach the existing boot error screen,
      // never turn a real event into the demo. Development keeps its explicit fallback.
      console.error("[config] runtime-config.json not reachable", {
        url: `${import.meta.env.BASE_URL}runtime-config.json`,
        status: res.status,
        statusText: res.statusText,
        developmentFallbackEnabled: !import.meta.env.PROD,
      });
      return unavailableConfig();
    }
    const value: unknown = await res.json();
    const runtime = readRuntimeConfig(value);
    const mode = runtime.mode ?? DEV_FALLBACK.mode;
    const cloudMode = isCloudMode(runtime.cloudMode) ? runtime.cloudMode : defaultCloudMode(mode);
    const apiBaseUrl = runtime.apiBaseUrl ?? DEV_FALLBACK.apiBaseUrl;
    // Issue #871: backend mode は HTTPS 必須 (= teamLoginKey を attacker に漏らさない)。
    // Issue #1975: ただし loopback http (= local self-paced mode の `http://127.0.0.1:<port>`) は
    // 同一マシン内で外部に出ず bearer 漏洩経路にならないため例外的に許容する。
    if (!allowedApiUrl(mode, apiBaseUrl)) {
      console.error("[config] runtime-config.json apiBaseUrl is not HTTPS in backend mode", {
        apiBaseUrl,
      });
      return unavailableConfig();
    }
    if (exposesLocalLoginKey(runtime, apiBaseUrl)) {
      console.error(
        "[config] runtime-config.json carries localTeamLoginKey outside loopback. Remove the key and rotate it.",
      );
      return unavailableConfig();
    }
    // #1420: coordination dispatcher URL も backend mode では HTTPS 必須 (= teamLoginKey 漏洩防止)。
    // 非 HTTPS なら coordination だけ無効化し (= undefined)、 portal 本体は通常起動させる。
    const coordinationApiUrl =
      runtime.coordinationApiUrl && (mode !== "backend" || isHttpsUrl(runtime.coordinationApiUrl))
        ? runtime.coordinationApiUrl
        : undefined;
    return {
      apiBaseUrl,
      eventTitle: runtime.eventTitle ?? DEV_FALLBACK.eventTitle,
      eventRegion: runtime.eventRegion ?? DEV_FALLBACK.eventRegion,
      mode,
      cloudMode,
      hasAws: advertisedCapability(runtime.hasAws),
      notificationsEnabled: advertisedCapability(runtime.notificationsEnabled),
      scoreTimelineEnabled: advertisedCapability(runtime.scoreTimelineEnabled),
      ...(cloudMode === "local" && runtime.localTeamLoginKey
        ? { localTeamLoginKey: runtime.localTeamLoginKey }
        : {}),
      ...(coordinationApiUrl ? { coordinationApiUrl } : {}),
    };
  } catch {
    return unavailableConfig();
  }
}
