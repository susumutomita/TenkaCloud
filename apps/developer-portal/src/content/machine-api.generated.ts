// GENERATED FILE — DO NOT EDIT.
// Source: docs/api/machine-api.openapi.json (historical SaaS archive; retired routes).
// Current local contract: rust/crates/cli/src/http/openapi-*.json and each listener /openapi.json.
// Regenerate with: bun run --filter @TenkaCloud/developer-portal generate:machine-api
//
// The spec is embedded, not fetched at runtime: the portal is a static export and
// must not reach out to GitHub or any other host to render its own reference.

// 上流 spec は OpenAPI の任意フィールド (license / parameters / requestBody ...) を持つ。
// portal が読む必要のあるものだけを名前で型付けし、残りは index signature で受ける。
export interface MachineApiSpec {
  readonly openapi: string;
  readonly info: {
    readonly title: string;
    readonly version: string;
    readonly description: string;
  } & {
    readonly [key: string]: unknown;
  };
  readonly servers: readonly unknown[];
  readonly paths: Record<string, Record<string, MachineApiOperation>>;
  readonly components: Record<string, unknown>;
}

export interface MachineApiOperation {
  readonly operationId: string;
  readonly summary: string;
  readonly description: string;
  readonly tags: readonly string[];
  readonly security: readonly Record<string, readonly string[]>[];
  readonly "x-tenkacloud-capability": string;
  readonly responses: Record<
    string,
    { readonly description: string } & { readonly [key: string]: unknown }
  >;
  readonly [key: string]: unknown;
}

export const MACHINE_API_SPEC: MachineApiSpec = {
  openapi: "3.1.0",
  info: {
    title: "TenkaCloud Machine API",
    version: "1.1.0",
    description:
      "Historical SaaS machine API archive. These routes are absent from the current host. The retired scripts/openapi/generate.ts is no longer available. For the current minimal local event lifecycle, run make local and open host :5174/api-docs or participant :5175/api-docs; each listener serves /openapi.json. Cloud Try It requires separate configuration. Machine-to-machine surface of the TenkaCloud Tenant API. A machine principal holds the role `TenantMachine`, which no destructive route accepts, so the operations below are the complete surface reachable with a machine credential. This reference is generated from the platform's own route table and validation schemas.",
    license: {
      name: "Apache-2.0",
      identifier: "Apache-2.0",
    },
  },
  servers: [
    {
      url: "{machineApiBaseUrl}",
      description:
        "Per-tenant machine API base URL. Take it from the tenant stack output `MachineApiUrl`. There is no shared production host.",
      variables: {
        machineApiBaseUrl: {
          default: "https://example.invalid/prod",
          description: "Replace with your tenant's MachineApiUrl output.",
        },
      },
    },
  ],
  paths: {
    "/deployments": {
      get: {
        operationId: "getDeployments",
        summary: "List deployments for the calling tenant",
        description:
          "Returns the tenant's deployment jobs, newest first. The tenant is taken from the token's binding scope; there is no tenant parameter.",
        tags: ["deployments"],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/deployments/{jobId}": {
      get: {
        operationId: "getDeploymentsByJobId",
        summary: "Get one deployment",
        description: "Returns a single deployment job owned by the calling tenant.",
        tags: ["deployments"],
        parameters: [
          {
            name: "jobId",
            in: "path",
            required: true,
            schema: {
              type: "string",
              description: "Deployment job id (ULID).",
            },
          },
        ],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/deployments/{jobId}/stack-progress": {
      get: {
        operationId: "getDeploymentsByJobIdStackProgress",
        summary: "Get CloudFormation progress for a deployment",
        description:
          "Returns stack events and resources for the job. Separate from the job itself because the CloudFormation calls are slow and may throttle.",
        tags: ["deployments"],
        parameters: [
          {
            name: "jobId",
            in: "path",
            required: true,
            schema: {
              type: "string",
              description: "Deployment job id (ULID).",
            },
          },
        ],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/problems/{problemId}/deployments": {
      get: {
        operationId: "getProblemsByProblemIdDeployments",
        summary: "List deployments of one problem",
        description: "Returns the tenant's deployment jobs for a single problem.",
        tags: ["deployments"],
        parameters: [
          {
            name: "problemId",
            in: "path",
            required: true,
            schema: {
              type: "string",
              description: "Problem id from the catalog.",
            },
          },
        ],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/events": {
      get: {
        operationId: "getEvents",
        summary: "List events",
        description: "Returns the tenant's competition events.",
        tags: ["events"],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/events/{eventId}": {
      get: {
        operationId: "getEventsByEventId",
        summary: "Get one event",
        description:
          "Returns a single event. Team login keys are never included on this path for a machine principal.",
        tags: ["events"],
        parameters: [
          {
            name: "eventId",
            in: "path",
            required: true,
            schema: {
              type: "string",
              description: "Event id (ULID).",
            },
          },
        ],
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.read"],
          },
        ],
        "x-tenkacloud-capability": "read",
      },
    },
    "/problems/{problemId}/deploy": {
      post: {
        operationId: "postProblemsByProblemIdDeploy",
        summary: "Start a deployment",
        description: "Starts a deployment of one problem for one team and returns the job id.",
        tags: ["deployments"],
        parameters: [
          {
            name: "problemId",
            in: "path",
            required: true,
            schema: {
              type: "string",
              description: "Problem id from the catalog.",
            },
          },
          {
            name: "Idempotency-Key",
            in: "header",
            required: false,
            schema: {
              type: "string",
              description:
                "Optional retry-safety key. Send a sufficiently random string (a v4 UUID, max 255 chars). A resend with the same key returns the first request's status and body instead of starting a second deployment. Reusing a key with a different body is rejected; keys expire after 24 hours.",
            },
          },
        ],
        requestBody: {
          required: true,
          content: {
            "application/json": {
              schema: {
                type: "object",
                properties: {
                  region: {
                    type: "string",
                    pattern: "^[a-z]{2}-[a-z]+-\\d+$",
                  },
                  awsAccountId: {
                    type: "string",
                    pattern: "^\\d{12}$",
                  },
                  teamName: {
                    type: "string",
                    minLength: 1,
                    maxLength: 40,
                    pattern: "^[A-Za-z0-9 _-]+$",
                  },
                  accountGroupId: {
                    type: "string",
                  },
                  problemSetId: {
                    type: "string",
                  },
                },
                additionalProperties: false,
                required: ["region", "awsAccountId", "teamName"],
              },
            },
          },
        },
        responses: {
          "200": {
            description: "OK",
          },
          "202": {
            description: "Deployment accepted",
            content: {
              "application/json": {
                schema: {
                  type: "object",
                  properties: {
                    jobId: {
                      type: "string",
                    },
                    status: {
                      type: "string",
                      enum: [
                        "PENDING",
                        "APPROVAL_PENDING",
                        "IN_PROGRESS",
                        "COMPLETE",
                        "FAILED",
                        "DELETING",
                        "DELETED",
                        "EXPIRED",
                        "AUTO_DELETED",
                      ],
                    },
                    namePrefix: {
                      type: "string",
                    },
                    teamLoginKey: {
                      type: "string",
                    },
                    expiresAt: {
                      type: "number",
                    },
                  },
                  additionalProperties: false,
                  required: ["jobId", "status", "namePrefix", "teamLoginKey", "expiresAt"],
                },
              },
            },
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
          "409": {
            description:
              "A request with the same `Idempotency-Key` is still running (`idempotency_request_in_progress`). Retry shortly.",
          },
          "422": {
            description:
              "The `Idempotency-Key` was reused with a different request body (`idempotency_key_reused`).",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.deploy"],
          },
        ],
        "x-tenkacloud-capability": "deploy",
      },
    },
    "/deployments/retry": {
      post: {
        operationId: "postDeploymentsRetry",
        summary: "Re-queue failed deployments",
        description:
          "Re-queues deployment jobs that ended in FAILED onto the same pipeline a fresh deploy uses. Idempotent: rows that succeeded, are still running, or belong to another tenant are skipped and reported rather than touched.",
        tags: ["deployments"],
        requestBody: {
          required: true,
          content: {
            "application/json": {
              schema: {
                type: "object",
                properties: {
                  failedJobIds: {
                    type: "array",
                    items: {
                      type: "string",
                      pattern: "^[0-9A-HJKMNP-TV-Z]{26}$",
                    },
                  },
                },
                additionalProperties: false,
                required: ["failedJobIds"],
              },
            },
          },
        },
        responses: {
          "200": {
            description: "OK",
          },
          "401": {
            description: "The token is missing, expired, or lacks the required scope.",
          },
          "403": {
            description:
              "The machine credential is not allowed to call this route (`forbidden_machine_route`) or its role is rejected (`forbidden_role`).",
          },
          "404": {
            description: "Not found within the calling tenant.",
          },
        },
        security: [
          {
            TenkaCloudMachineOAuth: ["tenkacloud/ops.write"],
          },
        ],
        "x-tenkacloud-capability": "write",
      },
    },
  },
  components: {
    securitySchemes: {
      TenkaCloudMachineOAuth: {
        type: "oauth2",
        description:
          "Cognito client credentials. The access token lives for 15 minutes. Every token must also carry the tenant binding scope `tc-tenant-<tenantId>/bind`; a token without exactly one binding scope is rejected.",
        flows: {
          clientCredentials: {
            tokenUrl: "{cognitoDomain}/oauth2/token",
            scopes: {
              "tenkacloud/ops.read": "Read deployments and events.",
              "tenkacloud/ops.deploy": "Start a deployment.",
              "tenkacloud/ops.write": "Re-queue failed deployments.",
            },
          },
        },
      },
    },
  },
};

export interface MachineApiOperationRow {
  readonly method: string;
  readonly path: string;
  readonly operationId: string;
  readonly summary: string;
  readonly capability: string;
  readonly scope: string;
}

/** Flat operation list for the static table rendered next to the Scalar reference. */
export function listMachineApiOperations(): MachineApiOperationRow[] {
  return Object.entries(MACHINE_API_SPEC.paths).flatMap(([path, methods]) =>
    Object.entries(methods).map(([method, operation]) => ({
      method: method.toUpperCase(),
      path,
      operationId: operation.operationId,
      summary: operation.summary,
      capability: operation["x-tenkacloud-capability"],
      scope: Object.values(operation.security[0] ?? {})[0]?.[0] ?? "",
    })),
  );
}
