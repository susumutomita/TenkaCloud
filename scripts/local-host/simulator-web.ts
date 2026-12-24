import { normalizeSimulatorEndpointUrl } from "@tenkacloud/portal-contracts";

/** One deployed API Gateway stage, read from the stack output that names its public address. */
export interface StageAddress {
  readonly apiId: string;
  readonly region: string;
  /** The stage's own path, for example `/play/`. It is the only path the relay requests. */
  readonly path: string;
}

/**
 * Requests one deployed stage through the Simulator. The Simulator answers no API Gateway address
 * without its operator token, which must never reach a browser, so the host relays the page on the
 * environment's own exercise gateway.
 */
export type SimulatorWeb = (
  address: StageAddress,
  request: {
    readonly method: string;
    readonly search?: string;
    readonly contentType?: string;
    readonly body?: ArrayBuffer;
  },
  timeoutMs?: number,
) => Promise<Response>;

const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
/** Below the exercise gateway's 15-second socket limit, so a slow function is reported as such. */
const REQUEST_TIMEOUT_MS = 14_000;
/** The first call of a new Simulator process compiles its Python runtime. */
export const FIRST_REQUEST_TIMEOUT_MS = 60_000;

export function stageAddress(output: string | undefined, region: string): StageAddress {
  const match =
    /^https:\/\/([a-z0-9]{10})\.execute-api\.([a-z0-9-]+)\.amazonaws\.com(\/[A-Za-z0-9_-]{1,128}\/)$/u.exec(
      output ?? "",
    );
  if (!match?.[1] || !match[3] || match[2] !== region)
    throw new Error("The stack did not return the address of its own API Gateway stage.");
  return { apiId: match[1], region, path: match[3] };
}

async function boundedBody(response: Response): Promise<Buffer> {
  if (!response.body) return Buffer.alloc(0);
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) return Buffer.concat(chunks);
      size += next.value.length;
      if (size > MAX_RESPONSE_BYTES) throw new Error("Simulator page exceeded its size limit.");
      chunks.push(next.value);
    }
  } finally {
    await reader.cancel();
  }
}

/**
 * The Simulator labels every deployed API answer as a download, to keep applications off its own
 * origin. The exercise gateway is a separate origin, so the label can be restored: a JSON document
 * or the page itself, which are the only two things a reviewed problem returns.
 */
function contentType(body: Buffer): string {
  try {
    JSON.parse(body.toString("utf8"));
    return "application/json; charset=utf-8";
  } catch {
    return "text/html; charset=utf-8";
  }
}

export function connectSimulatorWeb(
  endpoint: string,
  operatorToken: string,
  guard: () => void,
  httpFetch: (url: string, init: RequestInit) => Promise<Response> = fetch,
): SimulatorWeb {
  const origin = normalizeSimulatorEndpointUrl(endpoint);
  return async (address, request, timeoutMs = REQUEST_TIMEOUT_MS) => {
    guard();
    const url = new URL(
      `/_simulator/providers/aws/_execute-api/${address.region}/${address.apiId}${address.path}`,
      origin,
    );
    url.search = request.search ?? "";
    const result = await httpFetch(url.href, {
      method: request.method,
      // Only these headers: a participant must not add Simulator identity or service headers to a
      // request that carries the operator token.
      headers: {
        "X-Simulator-Token": operatorToken,
        ...(request.contentType ? { "Content-Type": request.contentType } : {}),
      },
      ...(request.body ? { body: request.body } : {}),
      redirect: "error",
      signal: AbortSignal.timeout(timeoutMs),
    });
    const body = await boundedBody(result);
    return new Response(body.length > 0 ? new Uint8Array(body) : null, {
      status: result.status,
      headers: { "content-type": contentType(body) },
    });
  };
}
