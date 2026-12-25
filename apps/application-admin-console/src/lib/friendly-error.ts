import { ApiError } from "../api/client";

/**
 * Issue #665: サーバーが返す `{ error: <code>, message }` JSON を人間可読に変換する helper。
 *
 * `${err.status}: API ${status}: { "error": "...", ... }` のような二重 prefix + raw JSON を
 * 画面に出さない。 決まった説明が必要な code だけ専用の対応表を持ち、 それ以外は HTTP status と
 * サーバーの message を出す。
 */

export interface FriendlyError {
  readonly title: string;
  readonly hint?: string;
}

interface BackendErrorEnvelope {
  readonly error?: unknown;
  readonly message?: unknown;
}

/** 種類を分けていない拒否の code。 説明は message にあるので、 code は画面に出さない。 */
const UNCLASSIFIED = "request_failed";

const KNOWN_ERRORS: Readonly<Record<string, FriendlyError>> = {
  // Issue #3290: 組織ごと・provider ごとの team 認証情報の上限 (1 event の最大チーム数)。
  team_credential_limit_reached: {
    title: "チームの認証情報はこれ以上登録できません",
    hint: "登録できるのはクラウドごとに 1 つのイベントの最大チーム数 (99) までです。 使い終わったチームの認証情報を失効してから登録してください。 登録済みのチームの上書きはできます",
  },
};

/**
 * `{ "error": "request_failed", "message": "..." }` のような response の raw body を読む。
 *
 * ApiError.message は `"API 422: <raw body>"` 形式なので、 まず raw body を切り出してから
 * JSON.parse を試みる。parse 失敗時は undefined を返し caller 側で fallback する。
 */
function extractBackendEnvelope(rawMessage: string): BackendErrorEnvelope | null {
  let body = rawMessage;
  while (true) {
    const m = body.match(/^API \d+:\s*(\S.*)?$/s);
    if (!m) break;
    body = m[1] ?? "";
  }
  if (!body.startsWith("{")) return null;
  try {
    const parsed = JSON.parse(body) as unknown;
    // body は "{" 始まりに限定済 (上の guard) なので parse 成功時は必ず object。
    // 非 object 分岐は到達不能な防御 guard。
    /* v8 ignore next */
    if (!parsed || typeof parsed !== "object") return null;
    return parsed as BackendErrorEnvelope;
  } catch {
    return null;
  }
}

function extractErrorCode(envelope: BackendErrorEnvelope): string | null {
  const code = envelope.error;
  return typeof code === "string" && code !== UNCLASSIFIED ? code : null;
}

/**
 * `ApiError` や Error / unknown を `FriendlyError` に変換する。
 *
 * - 既知の backend error code は専用 mapping を返す
 * - 未知の code でも、 raw JSON は drop して title だけ表示
 * - HTTP status code は title に併記 (= 422 / 500 / 等を operator が判別可能に)
 */
function fromBackendEnvelope(status: number, envelope: BackendErrorEnvelope): FriendlyError {
  const code = extractErrorCode(envelope);
  if (code && KNOWN_ERRORS[code]) return KNOWN_ERRORS[code];
  const msg = typeof envelope.message === "string" ? envelope.message : undefined;
  const codeOrMsg = code ?? msg;
  return {
    title: codeOrMsg ? `エラー (${status}) — ${codeOrMsg}` : `エラー (${status})`,
    hint: code && msg ? msg : undefined,
  };
}

function fromApiError(err: ApiError): FriendlyError {
  const envelope = extractBackendEnvelope(err.message);
  if (envelope) return fromBackendEnvelope(err.status, envelope);
  return {
    title: `エラー (${err.status})`,
    hint: err.message.replace(/^API \d+:\s*/, "").trim() || undefined,
  };
}

export function toFriendlyError(err: unknown): FriendlyError {
  if (err instanceof ApiError) return fromApiError(err);
  if (err instanceof Error) return { title: err.message };
  return { title: String(err) };
}
