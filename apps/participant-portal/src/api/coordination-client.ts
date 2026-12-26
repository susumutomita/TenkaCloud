import { authorizationHeader } from "@tenkacloud/web-kit/cookie-session";
import { newOperationKey } from "@tenkacloud/web-kit/pending-operation";
import { StatusCodes } from "http-status-codes";

/**
 * Issue #1420: 参加者間 coordination の op 提出 / projection polling client。
 *
 * host は `coordinationApiUrl` で operation の受付と projection の配信を行う。
 * portal slot (= 問題が同梱する UI) がこの client で op を送り、 自チーム向け projection を polling する。
 * backend の {@link CoordinationHandlerOutcome} に対応する discriminated union を返し、 caller (slot)
 * が `kind` で分岐する。 polling 方針は AGENTS.md (SSE 不使用) に従い、 呼び出し側 setInterval で行う。
 */
export type CoordinationOutcome =
  | { readonly kind: "ok"; readonly projection: unknown }
  | { readonly kind: "rejected"; readonly error: string }
  | { readonly kind: "conflict" }
  | { readonly kind: "unavailable" }
  | { readonly kind: "not_configured" }
  | { readonly kind: "unauthorized" };

function coordinationUrl(base: string, path: string): string {
  const root = base.endsWith("/") ? base : `${base}/`;
  return new URL(path, root).toString();
}

async function mapResponse(res: Response): Promise<CoordinationOutcome> {
  switch (res.status) {
    case StatusCodes.OK: {
      const body = (await res.json()) as { projection?: unknown };
      return { kind: "ok", projection: body.projection };
    }
    case StatusCodes.UNPROCESSABLE_ENTITY: {
      const body = (await res.json().catch(() => ({}))) as { error?: string };
      return { kind: "rejected", error: body.error ?? "rejected" };
    }
    case StatusCodes.CONFLICT: {
      const body = (await res.json().catch(() => ({}))) as { error?: string } | null;
      if (body?.error === "coordination_run_changed")
        return { kind: "rejected", error: body.error };
      return { kind: "conflict" };
    }
    case StatusCodes.TOO_MANY_REQUESTS:
    case StatusCodes.INTERNAL_SERVER_ERROR:
    case StatusCodes.BAD_GATEWAY:
    case StatusCodes.GATEWAY_TIMEOUT:
    case StatusCodes.SERVICE_UNAVAILABLE:
      return { kind: "unavailable" };
    case StatusCodes.UNAUTHORIZED:
      return { kind: "unauthorized" };
    default:
      // 404 (= coordination 未宣言) その他は not_configured に倒し、 slot は通常表示にフォールバック。
      return { kind: "not_configured" };
  }
}

/** Submit a team operation; runId pins retries to the cloud coordination pointer or local jobId. */
export async function submitCoordinationOp(
  coordinationApiUrl: string,
  sessionToken: string,
  op: unknown,
  signal?: AbortSignal,
  operationKey: string = newOperationKey(),
  runId?: string,
): Promise<CoordinationOutcome> {
  const res = await fetch(coordinationUrl(coordinationApiUrl, "portal/me/coordination/op"), {
    method: "POST",
    headers: {
      ...authorizationHeader(sessionToken),
      "content-type": "application/json",
      "Idempotency-Key": operationKey,
    },
    body: JSON.stringify({ op, ...(runId ? { runId } : {}) }),
    signal,
  });
  return mapResponse(res);
}

/** Reads the private team projection; the authoritative server tick may persist state/scoring. */
export async function getCoordinationProjection(
  coordinationApiUrl: string,
  sessionToken: string,
  signal?: AbortSignal,
): Promise<CoordinationOutcome> {
  const res = await fetch(
    coordinationUrl(coordinationApiUrl, "portal/me/coordination/projection"),
    { headers: authorizationHeader(sessionToken), signal },
  );
  return mapResponse(res);
}
