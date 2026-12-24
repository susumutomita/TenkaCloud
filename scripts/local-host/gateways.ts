import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { proxyApplication } from "./application-proxy";
import { randomToken } from "./auth";
import { type GatewayPortRange, gatewayOffset, gatewayPort } from "./gateway-ports";
import { closeServer, errorResponse, listen, readBody } from "./http";
import { HostError, type Job, type Team } from "./model";
import type { HostingService } from "./service";
import { digest } from "./store";

interface Grant {
  keyHash: string;
  expires: number;
  returnPath?: string;
}

interface Gateway {
  readonly url: string;
  /** The runtime slot and upstream this gateway was opened for. */
  readonly offset: number;
  readonly upstreamOrigin: string;
  matches(job: Job): boolean;
  link(team: Team, path?: string): string;
  close(): Promise<void>;
}

interface Route {
  method: "GET" | "POST";
  path: "/" | "/healthz" | "/login";
}

/** The only upstream requests a gateway issues: sqli-demo's three reviewed routes. The
 * proxied path is always taken from this table, never from the participant's request URL. */
const ROUTES: readonly Route[] = [
  { method: "GET", path: "/" },
  { method: "GET", path: "/healthz" },
  { method: "POST", path: "/login" },
];
const SESSION_LIMIT = 256;
const MAX_UPSTREAM_BYTES = 2 * 1024 * 1024;
const inputTypes = /^(application\/json|application\/x-www-form-urlencoded)(?:;|$)/iu;
const outputTypes = /^(text\/html|application\/json)(?:;|$)/iu;

async function collectUpstream(result: Response): Promise<Buffer> {
  if (!result.body) throw new HostError(502, "Challenge returned no response body.");
  const reader = result.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      total += next.value.length;
      if (total > MAX_UPSTREAM_BYTES)
        throw new HostError(502, "Challenge response exceeded its limit.");
      chunks.push(next.value);
    }
  } finally {
    await reader.cancel();
  }
  return Buffer.concat(chunks);
}

/** One loopback/LAN listener per deployed job, on its own origin. Browser sessions are
 * created only through one-use tickets issued from an authenticated team view. */
class JobGateway implements Gateway {
  private origin = "";
  private readonly pending = new Map<string, Grant>();
  private readonly sessions = new Map<string, Grant>();
  private readonly cookieName: string;
  private readonly server = createServer((request, response) => {
    void this.handle(request, response).catch((error) => errorResponse(response, error));
  });
  constructor(
    private readonly job: Job,
    private readonly upstream: URL,
    private readonly service: HostingService,
    private readonly authorizePeer?: (remote: string, job: Job) => void,
  ) {
    this.cookieName = `tc_exercise_${job.jobId.toLowerCase()}`;
    this.server.headersTimeout = 10_000;
    this.server.requestTimeout = 15_000;
    this.server.setTimeout(15_000, (socket) => socket.destroy());
  }
  async listen(hostname: string, port: number): Promise<void> {
    try {
      this.origin = await listen(this.server, hostname, port);
    } catch (error) {
      if (error instanceof Error && "code" in error && error.code === "EADDRINUSE")
        throw new HostError(
          503,
          `Exercise gateway port ${String(port)} is used by another process. Free it, or restart the host with a different --gateway-ports range.`,
        );
      throw error;
    }
  }
  get url(): string {
    return this.origin;
  }
  get offset(): number {
    return this.job.offset;
  }
  get upstreamOrigin(): string {
    return this.upstream.origin;
  }
  matches(job: Job): boolean {
    return (
      this.job.offset === job.offset &&
      this.job.unit === job.unit &&
      this.job.definition === job.definition &&
      this.job.deployedAt === job.deployedAt &&
      this.job.gatewaySlot === job.gatewaySlot
    );
  }
  close(): Promise<void> {
    return closeServer(this.server);
  }
  link(team: Team, path = "/"): string {
    this.expire();
    const keyHash = digest(team.loginKey);
    this.service.authorizeSurface(this.job.jobId, keyHash);
    if (this.pending.size >= SESSION_LIMIT)
      throw new HostError(429, "Too many pending challenge handoffs; retry in one minute.");
    const ticket = randomToken();
    const target = new URL(path, this.upstream.origin);
    if (target.origin !== this.upstream.origin || target.pathname === "/__join")
      throw new HostError(400, "Invalid challenge entry path.");
    this.pending.set(ticket, {
      keyHash,
      expires: this.service.now() + 60_000,
      returnPath: target.pathname + target.search,
    });
    return `${this.origin}/__join?ticket=${ticket}`;
  }
  private expire(): void {
    const now = this.service.now();
    for (const [key, grant] of this.sessions) if (grant.expires <= now) this.sessions.delete(key);
    for (const [ticket, grant] of this.pending)
      if (grant.expires <= now) this.pending.delete(ticket);
  }
  private async handle(request: IncomingMessage, response: ServerResponse): Promise<void> {
    this.authorizePeer?.(request.socket.remoteAddress ?? "", this.job);
    if (request.headers.host !== new URL(this.origin).host)
      throw new HostError(403, "Untrusted challenge Host header.");
    const url = new URL(request.url ?? "/", this.origin);
    if (url.origin !== this.origin) throw new HostError(403, "Invalid challenge request target.");
    this.expire();
    this.assertCurrent();
    if (request.method === "GET" && url.pathname === "/__join") {
      this.join(url.searchParams.get("ticket") ?? "", response);
      return;
    }
    this.authenticate(request);
    const policy = this.service.engine.gatewayPolicy?.(this.job);
    if (policy?.applicationRoutes) {
      await proxyApplication({
        request,
        response,
        upstream: this.upstream,
        origin: this.origin,
        deniedPaths: policy.deniedPaths,
        keyHash: digest(this.service.store.team(this.job.teamId).loginKey),
        authorize: () => {
          this.assertCurrent();
          return this.authenticate(request);
        },
        transport: this.service.engine.surfaceTransport?.(this.job),
      });
      return;
    }
    const route = ROUTES.find(
      (candidate) => candidate.method === request.method && candidate.path === url.pathname,
    );
    if (!route) throw new HostError(404, "Challenge route not exposed.");
    await this.proxy(request, response, route);
  }
  /**
   * Defence in depth: this gateway was opened for one runtime slot and upstream. If the stored
   * job has since moved (rebuilt elsewhere, removed, or no longer running), never forward.
   */
  private assertCurrent(): void {
    const current = this.service.store.job(this.job.jobId);
    let upstream: string;
    try {
      upstream = new URL(this.service.engine.surface(current)).origin;
    } catch {
      upstream = "";
    }
    if (
      current.offset !== this.job.offset ||
      upstream !== this.upstream.origin ||
      current.definition !== this.job.definition ||
      current.unit !== this.job.unit ||
      current.deployedAt !== this.job.deployedAt ||
      current.gatewaySlot !== this.job.gatewaySlot
    )
      throw new HostError(
        409,
        "This environment changed. Open it again from your team's participant portal.",
      );
  }
  private join(ticket: string, response: ServerResponse): void {
    const grant = this.pending.get(ticket);
    if (!grant)
      throw new HostError(
        401,
        "Challenge link expired or already used. Open it again from the participant portal.",
      );
    this.pending.delete(ticket);
    this.service.authorizeSurface(this.job.jobId, grant.keyHash);
    if (this.sessions.size >= SESSION_LIMIT)
      throw new HostError(429, "Too many challenge browser sessions.");
    // A random session identifier; the team key never reaches the exercise origin.
    const token = randomToken();
    this.sessions.set(digest(token), {
      keyHash: grant.keyHash,
      expires: this.service.now() + 60 * 60_000,
    });
    response.writeHead(303, {
      location: grant.returnPath ?? "/",
      "cache-control": "no-store",
      "referrer-policy": "no-referrer",
      "set-cookie": `${this.cookieName}=${token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=3600`,
    });
    response.end();
  }
  private authenticate(request: IncomingMessage): Job {
    this.authorizePeer?.(request.socket.remoteAddress ?? "", this.job);
    const prefix = `${this.cookieName}=`;
    const token =
      (request.headers.cookie ?? "")
        .split(";")
        .map((part) => part.trim())
        .find((part) => part.startsWith(prefix))
        ?.slice(prefix.length) ?? "";
    const grant = this.sessions.get(digest(token));
    if (!grant)
      throw new HostError(401, "Open this environment from your team's participant portal.");
    const job = this.service.authorizeSurface(this.job.jobId, grant.keyHash);
    if (request.headers.origin && request.headers.origin !== this.origin)
      throw new HostError(403, "Cross-origin challenge requests are forbidden.");
    return job;
  }
  private async proxy(
    request: IncomingMessage,
    response: ServerResponse,
    route: Route,
  ): Promise<void> {
    const type = request.headers["content-type"] ?? "application/x-www-form-urlencoded";
    let body: string | undefined;
    if (route.method === "POST") {
      if (request.headers.origin !== this.origin)
        throw new HostError(403, "A same-origin form submission is required.");
      if (!inputTypes.test(type)) throw new HostError(415, "Unsupported challenge input.");
      body = await readBody(request);
    }
    // Reading the body can take seconds: re-check the environment and the team's access
    // immediately before anything is forwarded.
    this.assertCurrent();
    const forwarded = this.authenticate(request);
    const result = await fetch(new URL(route.path, this.upstream.origin), {
      method: route.method,
      body,
      headers: { "content-type": type, accept: "text/html,application/json" },
      redirect: "error",
      signal: AbortSignal.timeout(5000),
    });
    const responseType = result.headers.get("content-type") ?? "application/octet-stream";
    if (!outputTypes.test(responseType))
      throw new HostError(502, "Unsupported challenge response type.");
    const payload = await collectUpstream(result);
    // Buffer the response until access is checked again; no headers or body have been sent.
    this.assertCurrent();
    const current = this.authenticate(request);
    if (
      current.unit !== forwarded.unit ||
      current.definition !== forwarded.definition ||
      current.deployedAt !== forwarded.deployedAt
    )
      throw new HostError(
        409,
        "This environment changed. Open it again from the participant portal.",
      );
    response.writeHead(result.status, {
      "content-type": responseType,
      "cache-control": "no-store",
      "content-security-policy":
        "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
      "x-content-type-options": "nosniff",
      // Not `no-referrer`: browsers derive the Origin header of a form POST navigation from the
      // document's referrer policy, and `no-referrer` makes the exercise's own login form arrive
      // with `Origin: null`, which the same-origin check above rightly refuses. `same-origin`
      // still sends nothing to any other origin.
      "referrer-policy": "same-origin",
    });
    response.end(payload);
  }
}

/** The intentionally vulnerable exercise MUST NOT share the portal/admin origin.
 * Cookies/Authorization/Set-Cookie are never forwarded across the proxy boundary. */
export class SurfaceGateways {
  private readonly gateways = new Map<string, Promise<Gateway>>();
  /**
   * Each environment's gateway listens on the fixed port of its runtime slot, so the range the
   * host prints at startup is exactly what a LAN firewall has to allow.
   */
  constructor(
    private readonly hostname: string,
    private readonly service: HostingService,
    private readonly ports: GatewayPortRange,
    private readonly announce: (message: string) => void = () => undefined,
    private readonly authorizePeer?: (remote: string, job: Job) => void,
  ) {}
  async link(job: Job, team: Team, path?: string): Promise<string> {
    // The caller's job object may be a snapshot from before an await: use the stored job.
    const current = this.service.store.job(job.jobId);
    const existing = await this.existing(current);
    const entry = existing ? Promise.resolve(existing) : this.open(current);
    const gateway = await entry;
    try {
      return gateway.link(team, path);
    } catch (error) {
      // A gateway opened for a request that is not authorized must not keep its port.
      if (!existing) await this.closeJob(current.jobId);
      throw error;
    }
  }
  /** The open gateway for this job, unless it was opened for another slot or upstream. */
  private async existing(job: Job): Promise<Gateway | undefined> {
    const pending = this.gateways.get(job.jobId);
    if (!pending) return undefined;
    const gateway = await pending.catch(() => undefined);
    if (!gateway) return undefined;
    let upstream = "";
    try {
      upstream = new URL(this.service.engine.surface(job)).origin;
    } catch {
      upstream = "";
    }
    if (gateway.matches(job) && gateway.upstreamOrigin === upstream) return gateway;
    await this.closeJob(job.jobId);
    return undefined;
  }
  private open(job: Job): Promise<Gateway> {
    const gateway = this.create(job);
    this.gateways.set(job.jobId, gateway);
    void gateway.catch(() => {
      if (this.gateways.get(job.jobId) === gateway) this.gateways.delete(job.jobId);
    });
    return gateway;
  }
  async closeJob(jobId: string): Promise<void> {
    const pending = this.gateways.get(jobId);
    if (!pending) return;
    this.gateways.delete(jobId);
    // A creation that failed (for example a port held elsewhere) left nothing to close.
    const gateway = await pending.catch(() => undefined);
    await gateway?.close();
  }
  async close(): Promise<void> {
    await Promise.all([...this.gateways.keys()].map((jobId) => this.closeJob(jobId)));
  }
  private async create(job: Job): Promise<Gateway> {
    const upstream = new URL(this.service.engine.surface(job));
    if (
      upstream.protocol !== "http:" ||
      !["127.0.0.1", "[::1]"].includes(upstream.hostname) ||
      upstream.username ||
      upstream.password
    )
      throw new Error("Challenge surface must be an explicit loopback HTTP endpoint.");
    const gateway = new JobGateway(job, upstream, this.service, this.authorizePeer);
    await gateway.listen(this.hostname, gatewayPort(this.ports, gatewayOffset(job)));
    const team = this.service.store.team(job.teamId);
    this.announce(`Exercise gateway for ${team.internalSlug} / ${job.problemId}: ${gateway.url}`);
    return gateway;
  }
}
