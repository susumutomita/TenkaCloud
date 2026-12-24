import {
  DIVISION_INSTRUCTION_MAX_LENGTH,
  DIVISION_TEXT_MAX_LENGTH,
  TEAM_DIVISIONS,
} from "../../packages/portal-contracts/src/divisions";

/** Curated local-host contract. service.ts remains the routing/validation authority. */
const string = { type: "string" };
const object = (properties: Record<string, unknown>, required: string[] = []) => ({
  type: "object",
  properties,
  required,
});
const array = (items: unknown) => ({ type: "array", items });
const problemId = {
  name: "problemId",
  in: "path",
  required: true,
  schema: { type: "string", pattern: "^[a-z0-9][a-z0-9-]{0,127}$" },
};
const slot = { name: "slot", in: "path", required: true, schema: string };
const eventId = { name: "eventId", in: "path", required: true, schema: string };
const error = { description: "Request rejected; JSON error, kind and message." };
const bearer = (description: string) => ({ type: "http", scheme: "bearer", description });
function operation(
  id: string,
  summary: string,
  status = 200,
  schema?: unknown,
  parameters: unknown[] = [],
  example?: unknown,
) {
  return {
    operationId: id,
    summary,
    parameters,
    ...(schema
      ? {
          requestBody: {
            required: true,
            content: {
              "application/json": { schema, ...(example !== undefined ? { example } : {}) },
            },
          },
        }
      : {}),
    responses: {
      [status]: {
        description: "Successful operation; response fields depend on runtime and event state.",
        content: { "application/json": { schema: { type: "object" } } },
      },
      400: error,
      401: error,
      403: error,
      404: error,
      409: error,
      422: error,
    },
  };
}
export function localOpenApi(role: "admin" | "participant") {
  const paths: Record<
    string,
    Record<string, ReturnType<typeof operation> & { description?: string; security?: unknown[] }>
  > = role === "admin"
    ? {
        "/events/{eventId}/internet-access": {
          get: operation(
            "getInternetAccess",
            "List declared Internet requests and organizer approvals",
            200,
            undefined,
            [eventId],
          ),
        },
        "/events/{eventId}/internet-access/{problemId}": {
          put: operation(
            "approveInternetAccess",
            "Approve individual IP and TCP port requests",
            200,
            object(
              { requestIds: { ...array(string), minItems: 1, maxItems: 8, uniqueItems: true } },
              ["requestIds"],
            ),
            [eventId, problemId],
          ),
          delete: operation(
            "revokeInternetAccess",
            "Revoke Internet access including running environments",
            200,
            undefined,
            [eventId, problemId],
          ),
        },
        "/host/login": {
          post: {
            ...operation(
              "loginHost",
              "Exchange local organizer key for an eight-hour session",
              200,
              object({ key: { ...string, format: "password", writeOnly: true } }, ["key"]),
            ),
            security: [],
            description:
              "Local key mode only. Copy idToken to Authorize. Do not use a team key here. Credentials stay in this page's memory; refresh clears authorization.",
          },
        },
        "/host/catalog": {
          get: {
            ...operation("hostCatalog", "List supported problems"),
            description:
              "An imported application problem (--application) is not in the bundled catalog, so its item also carries metadata: the public part of its metadata.json.",
          },
        },
        "/events": {
          get: operation("listEvents", "List events"),
          post: {
            ...operation(
              "createEvent",
              "Create event and issue team keys",
              201,
              object(
                {
                  name: string,
                  scoringAuthority: {
                    type: "string",
                    enum: ["ctfd"],
                    description:
                      "Optional, fixed at creation. Omission uses native host scoring. CTFd requires single-verdict Docker exercises.",
                  },
                  divisions: {
                    ...object(
                      {
                        agentModel: { ...string, maxLength: DIVISION_TEXT_MAX_LENGTH },
                        agentBudget: { ...string, maxLength: DIVISION_TEXT_MAX_LENGTH },
                      },
                      ["agentModel", "agentBudget"],
                    ),
                    description:
                      "Optional, fixed at creation. Splits the event into a human, a pair and an ai division; every team then needs teams[].division. Accepts only problems whose host/catalog item has supportsDivisions:true. Model and budget are the organizer's notes shown to every team; the host does not enforce them.",
                  },
                  teams: {
                    ...array(
                      object(
                        {
                          division: { type: "string", enum: [...TEAM_DIVISIONS] },
                          internalSlug: {
                            type: "string",
                            maxLength: 40,
                            pattern: "^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$",
                          },
                        },
                        ["internalSlug"],
                      ),
                    ),
                    minItems: 1,
                    maxItems: 40,
                  },
                  problems: {
                    ...array(object({ problemId: string }, ["problemId"])),
                    minItems: 1,
                  },
                },
                ["name", "teams", "problems"],
              ),
            ),
            description:
              "Select problemId from host/catalog. This minimal reference describes local problems only; AWS account configuration is outside its scope. Response includes eventId and teams[].teamLoginKey, plus teams[].agentKey for the pair and ai divisions. Keep those keys private.",
          },
        },
        "/events/{eventId}": {
          get: {
            ...operation("eventStatus", "Read event state, jobs and results", 200, undefined, [
              eventId,
              {
                name: "withTeamLoginKeys",
                in: "query",
                schema: { type: "boolean", default: false },
              },
              { name: "withScoreEvents", in: "query", schema: { type: "boolean", default: false } },
            ]),
            description:
              "Poll deploymentsByProblem for job status/operation/error for environment readiness. While an imported application starts, progress names its deployed stacks and its last output line. teams contains identifiers and names; withScoreEvents=true adds scoreEventsByTeam with projected totals and history. In an event with divisions, teams[].recovery holds the host's verdict (recovered, unstable, down, insufficient or violation) with the observed minutes it was judged from. Identifiers are not capabilities; authorization and event ownership still apply. Team keys require reveal-team-keys permission.",
          },
        },
        "/events/{eventId}/deploy": {
          post: {
            ...operation(
              "prepareEvent",
              "Accept environment preparation",
              202,
              {
                ...object({ retryFailedOnly: { type: "boolean", enum: [true] } }),
                additionalProperties: false,
              },
              [eventId],
              {},
            ),
            description:
              "Asynchronous acceptance, not completion. Poll GET /events/{eventId} until READY or inspect failed jobs. READY means the event is prepared; on-demand Docker jobs stay STOPPED until the participant starts them. While DEPLOYING, repeated preparation reuses existing jobs. A READY event rejects preparation; use retryFailedOnly for failed jobs before readiness. No new deployment engine is introduced.",
          },
        },
        "/events/{eventId}/schedule": {
          patch: {
            ...operation(
              "startEvent",
              "Start or schedule a prepared event",
              200,
              {
                additionalProperties: false,
                not: {
                  anyOf: [
                    { required: ["startNow", "startsAt"] },
                    { required: ["durationMinutes", "startsAt"] },
                    { required: ["durationMinutes", "endsAt"] },
                    { required: ["durationMinutes"], not: { required: ["startNow"] } },
                  ],
                },
                ...object({
                  startNow: { type: "boolean", enum: [true] },
                  startsAt: { type: "string", format: "date-time" },
                  endsAt: { type: "string", format: "date-time" },
                  durationMinutes: { type: "integer", minimum: 5, maximum: 240 },
                  scoreboardFreezeMinutes: { type: "integer", minimum: 0, maximum: 180 },
                }),
              },
              [eventId],
              { startNow: true },
            ),
            description:
              "Requires READY. Use startNow:true or startsAt, never both. endsAt must follow startsAt. durationMinutes requires startNow:true without startsAt or endsAt; the host sets endsAt to its own clock plus that many minutes. Participation is controlled by this schedule.",
          },
        },
        "/events/{eventId}/end": {
          post: operation("endEvent", "End competition and settle scoring", 200, undefined, [
            eventId,
          ]),
        },
      }
    : {
        "/portal/session": {
          post: {
            ...operation(
              "startSession",
              "Exchange the team login key or agent key for a session token",
            ),
            responses: {
              ...operation("startSession", "").responses,
              200: {
                description: "Session token and its expiry in epoch milliseconds.",
                content: {
                  "application/json": {
                    schema: object({ token: string, expiresAt: { type: "integer" } }, [
                      "token",
                      "expiresAt",
                    ]),
                  },
                },
              },
            },
            security: [{ teamKey: [] }],
            description:
              'The only operation that accepts teamLoginKey, or the agentKey of a team in the pair or ai division. The key decides whether later requests act as a person or as the AI agent; no request field can change it. An MCP client sends {"client":"mcp"} and is refused with 403 agent_key_required when it presents the login key of a team in a division. Copy token to Authorize as participantSession. The session ends after twelve hours and cannot be extended; exchange the key again. Rotating the team\'s key ends its sessions at once.',
          },
        },
        "/portal/me": {
          get: {
            ...operation("joinEvent", "Read the team's competition state"),
            description:
              "Authorize with the token from POST /portal/session. An expired session returns 401 with kind session_expired. There is no join mutation. Poll problems[].containerSession.status for on-demand Docker readiness: stopped, starting, running, stopping or error. Start a stopped environment through container/start and wait for running before submitting. Host session tokens are not team credentials. In an event with divisions, division tells who may operate this team, whether this credential only reads, and the host's recovery verdict. Read-only credentials receive no exercise links or stack outputs. In the ai division every operation of a person answers 403 division_read_only, and an operation of the agent outside play answers 409.",
          },
        },
        "/portal/me/division": {
          get: {
            ...operation("readDivision", "Read this team's division rules and recovery verdict"),
            description:
              "The division object of GET /portal/me. Teams outside a division get 404. In the ai division, instruction.text reaches the agent only after the event has started.",
          },
        },
        "/portal/me/division/instruction": {
          post: {
            ...operation(
              "sendDivisionInstruction",
              "Send the ai division's one instruction before the start",
              201,
              object(
                { text: { ...string, minLength: 1, maxLength: DIVISION_INSTRUCTION_MAX_LENGTH } },
                ["text"],
              ),
            ),
            description:
              "People of an ai division team only. Accepted once: a second or concurrent send answers 409 instruction_already_sent, and a send after the start 409 instruction_closed. It cannot be edited or withdrawn.",
          },
        },
        "/portal/me/problems/{problemId}": {
          get: {
            ...operation("readProblem", "Read one problem's competition state", 200, undefined, [
              problemId,
            ]),
            description:
              "The GET /portal/me shape with problems[] limited to this problem. Only this problem's exercise links are issued, so polling one environment does not issue handoffs for the team's other running environments. Unknown problems return 404.",
          },
        },
        "/portal/me/problems/{problemId}/state": {
          get: {
            ...operation(
              "readProblemState",
              "Read one problem's state without links",
              200,
              undefined,
              [problemId],
            ),
            description:
              "The GET /portal/me/problems/{problemId} shape with stackOutputs always empty: no exercise link or handoff is issued. Use it for readiness checks before container actions or flag evaluation. Unknown problems return 404.",
          },
        },
        "/portal/me/problems/{problemId}/container/start": {
          post: {
            ...operation(
              "startContainer",
              "Start or resume this team's on-demand environment",
              202,
              { type: "object", additionalProperties: false },
              [problemId],
              {},
            ),
            description:
              "During an active event, start the authenticated team's prepared Docker environment. No target selectors or options are accepted. 202 is acceptance: poll GET /portal/me until this problem's containerSession.status is running, or inspect error. An already running environment returns 200 without another start. Other runtime kinds return 404; their preparation already starts environments.",
            responses: {
              ...operation("startContainer", "", 202).responses,
              200: { description: "Already running; jobId and containerSession returned." },
            },
          },
        },
        "/portal/me/problems/{problemId}/endpoints": {
          get: operation(
            "listEndpoints",
            "List the scored endpoints and their registrations",
            200,
            undefined,
            [problemId],
          ),
        },
        "/portal/me/problems/{problemId}/endpoints/{slot}": {
          post: {
            ...operation(
              "registerEndpoint",
              "Register the URL the host scores for one endpoint",
              200,
              object({ url: { ...string, format: "uri" } }, ["url"]),
              [problemId, slot],
            ),
            description:
              "Uptime Battles only, while scoring is active. In an event with divisions only the team's own server is accepted; anything else answers 422 not_own_server.",
          },
          delete: operation(
            "unregisterEndpoint",
            "Remove one endpoint registration",
            200,
            undefined,
            [problemId, slot],
          ),
        },
        "/portal/me/cli-credentials": {
          get: {
            ...operation(
              "issueCliCredentials",
              "Issue temporary credentials for one team environment",
              200,
              undefined,
              [{ name: "jobId", in: "query", required: true, schema: string }],
            ),
            description:
              "jobId is problems[].jobId of the authenticated team. Credentials are limited to the participant viewer role of that environment and expire; use endpointUrl for a Simulator.",
          },
        },
        "/portal/me/score-events": {
          get: operation("teamResults", "Read this team's score events"),
        },
        "/portal/me/problems/{problemId}/evaluate": {
          post: {
            ...operation(
              "evaluateFlag",
              "Evaluate for an external scoreboard without saving host scores",
              200,
              {
                ...object({ submission: { ...string, format: "password", writeOnly: true } }, [
                  "submission",
                ]),
                additionalProperties: false,
              },
              [problemId],
            ),
            description:
              "Only private direct loopback connections to explicitly CTFd-scored events permit this endpoint. Public/proxy listeners and forwarded requests are rejected. Native-scored events reject it before verifier calls. Only the authenticated team's running single-flag Docker verifier is available. Event and progression gates apply. Returns {correct:boolean}; points, hints, score events and snapshots are not written. No target selectors or query parameters are accepted.",
          },
        },
        "/portal/me/submit-flag": {
          post: {
            ...operation(
              "submitFlag",
              "Submit a flag for this authenticated team",
              200,
              object(
                { problemId: string, flag: { ...string, format: "password", writeOnly: true } },
                ["problemId", "flag"],
              ),
              [
                {
                  name: "Idempotency-Key",
                  in: "header",
                  schema: { type: "string", pattern: "^[A-Za-z0-9_-]{8,128}$" },
                },
              ],
            ),
            description:
              "The problem environment must be running; READY event state alone does not start on-demand Docker. Team/event identity comes from the bearer credential. Do not include teamId or eventId. Reuse the same Idempotency-Key only for the identical submission; a changed body conflicts. Event schedule and scoring gates apply.",
          },
        },
      };
  return {
    openapi: "3.0.3",
    info: {
      title: `TenkaCloud local ${role} API`,
      version: "1.0.0",
      description:
        "Minimal local event lifecycle reference, not all API routes. Served by make local on this listener only. Cloud Cognito/CORS/API URL configuration is separate and Cloud Try It is not supported here.",
    },
    servers: [{ url: "/api", description: "This listener only" }],
    security: [{ [role === "admin" ? "hostSession" : "participantSession"]: [] }],
    components: {
      securitySchemes:
        role === "admin"
          ? { hostSession: bearer("idToken from local host/login; expires after eight hours") }
          : {
              teamKey: bearer(
                "Team login key or agent key issued by the host; POST /portal/session only",
              ),
              participantSession: bearer(
                "token from POST /portal/session; expires after twelve hours",
              ),
            },
    },
    paths,
  };
}
