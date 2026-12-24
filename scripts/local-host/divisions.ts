import {
  DIVISION_INSTRUCTION_MAX_LENGTH,
  DIVISION_TEXT_MAX_LENGTH,
  type DivisionActor,
  type DivisionInstructionView,
  type EventDivisions,
  type RecoveryJudgement,
  TEAM_DIVISIONS,
  type TeamDivision,
  type TeamDivisionView,
} from "../../packages/portal-contracts/src/divisions";
import type { ApiRequest, ApiResponse } from "../lib/hosting-api";
import { randomToken } from "./auth";
import type { StackDefinition, UptimeStackDefinition } from "./cloud-runtime-contract";
import {
  assertPlaying,
  gate,
  HostError,
  type HostedEvent,
  hasStarted,
  object,
  type Problem,
  scoringEnded,
  type Team,
  text,
} from "./model";
import { finishedMinutes, judgeRecovery, recoveryObservation } from "./recovery-verdict";
import type { HostStore } from "./store";

/** The signed-in team, which of its credentials signed in, and whether that one may only read. */
export interface ParticipantIdentity {
  readonly team: Team;
  readonly actor: DivisionActor;
  readonly readOnly: boolean;
}

export const DIVISION_PATH = "/portal/me/division";
export const INSTRUCTION_PATH = "/portal/me/division/instruction";

/**
 * Everything a read-only credential can reach. A path missing here is refused, so a new route
 * stays closed to the AI division's people until someone decides it only reads.
 */
const READ_ONLY_PATHS: readonly RegExp[] = [
  /^\/portal\/me$/u,
  /^\/portal\/me\/division$/u,
  /^\/portal\/me\/problems\/[a-z0-9][a-z0-9-]{0,127}(?:\/state|\/endpoints)?$/u,
  /^\/portal\/me\/(?:score-events|notifications|deploy-logs)$/u,
  /^\/portal\/leaderboard(?:\/score-events)?$/u,
];

function reads(request: ApiRequest): boolean {
  return request.method === "GET" && READ_ONLY_PATHS.some((path) => path.test(request.path));
}

function recoveryDefinition(problem: Problem): UptimeStackDefinition | undefined {
  const definition = JSON.parse(problem.definition) as Partial<StackDefinition>;
  return definition.kind === "cloudformation" && definition.scoring?.kind === "uptime-flat"
    ? (definition as UptimeStackDefinition)
    : undefined;
}

/** Divisions compare recovery, which the host can observe only in an uptime Battle. */
export function supportsDivisions(problem: Problem): boolean {
  return recoveryDefinition(problem) !== undefined;
}

/** The optional `divisions` of an event request, with the problems it may be combined with. */
export function eventDivisions(
  value: unknown,
  problems: readonly Problem[],
): EventDivisions | undefined {
  if (value === undefined) return undefined;
  const input = object(value);
  const divisions = {
    agentModel: text(input.agentModel, "divisions.agentModel", DIVISION_TEXT_MAX_LENGTH),
    agentBudget: text(input.agentBudget, "divisions.agentBudget", DIVISION_TEXT_MAX_LENGTH),
  };
  const unsupported = problems.find((problem) => !supportsDivisions(problem));
  if (unsupported)
    throw new HostError(
      422,
      `Divisions need uptime-scored recovery Battles; this problem is not one: ${unsupported.problemId}`,
      "division_problem_unsupported",
    );
  return divisions;
}

/** A team's division and, where an AI agent may operate, that agent's own credential. */
export function teamDivision(
  value: unknown,
  divisions: EventDivisions | undefined,
): Pick<Team, "division" | "agentKey"> {
  if (!divisions) {
    if (value === undefined) return {};
    throw new HostError(400, "Only an event with divisions can place a team in one.");
  }
  const division = TEAM_DIVISIONS.find((candidate) => candidate === value);
  if (!division) throw new HostError(400, "Choose human, pair or ai as every team's division.");
  return division === "human" ? { division } : { division, agentKey: randomToken() };
}

/** The viewer's own division first; divisions never share a ranking. */
export function splitByDivision(
  viewer: Team,
  teams: readonly Team[],
): { own: Team[]; others: { division: TeamDivision; teams: Team[] }[] } {
  return {
    own: teams.filter((team) => team.division === viewer.division),
    others: TEAM_DIVISIONS.filter((division) => division !== viewer.division)
      .map((division) => ({
        division,
        teams: teams.filter((team) => team.division === division),
      }))
      .filter((group) => group.teams.length > 0),
  };
}

function instructionText(value: unknown): string {
  const body = typeof value === "string" ? value.replaceAll("\r\n", "\n").trim() : "";
  const printable = [...body].every((character) => character >= " " || "\n\t".includes(character));
  if (!body || !printable || body.length > DIVISION_INSTRUCTION_MAX_LENGTH)
    throw new HostError(
      400,
      `The instruction must be text of 1 to ${DIVISION_INSTRUCTION_MAX_LENGTH} characters.`,
      "invalid_instruction",
    );
  return body;
}

/** Who may do what in each division. One gate, applied right after authentication. */
export class LocalDivisions {
  constructor(
    private readonly store: HostStore,
    private readonly now: () => number,
  ) {}

  /**
   * An MCP client says so when it signs in. It is refused with a person's key, so an AI tool is
   * not connected by accident. The host cannot recognise a client that hides what it is.
   */
  assertSignIn(team: Team, actor: DivisionActor, body: unknown): void {
    const client = body && typeof body === "object" && "client" in body ? body.client : undefined;
    if (!team.division || actor === "agent" || client !== "mcp") return;
    throw new HostError(
      403,
      "This key is for people. An AI agent signs in with the team's agent key, which the human division does not have.",
      "agent_key_required",
    );
  }

  /** Every participant request passes here, and nothing behind it asks again who is calling. */
  admit(team: Team, actor: DivisionActor, request: ApiRequest): ParticipantIdentity {
    switch (team.division) {
      case undefined:
      case "human":
        // Neither has an agent key, so an agent here is a record this host did not write.
        if (actor === "human") return { team, actor, readOnly: false };
        break;
      case "pair":
        return { team, actor, readOnly: false };
      case "ai":
        return this.admitAiDivision(team, actor, request);
    }
    throw new HostError(403, "This credential cannot operate this team.", "division_forbidden");
  }

  private admitAiDivision(
    team: Team,
    actor: DivisionActor,
    request: ApiRequest,
  ): ParticipantIdentity {
    const event = this.store.event(team.eventId);
    if (actor === "agent") {
      const playing = gate(event, this.now()).kind === "ok";
      if (!playing && !reads(request)) assertPlaying(event, this.now());
      return { team, actor, readOnly: !playing };
    }
    const instructs = request.method === "POST" && request.path === INSTRUCTION_PATH;
    if (!reads(request) && !instructs)
      throw new HostError(
        403,
        "In the AI division people only watch. Only the AI agent operates this team.",
        "division_read_only",
      );
    return { team, actor, readOnly: true };
  }

  route(identity: ParticipantIdentity, request: ApiRequest): ApiResponse {
    if (request.method === "GET" && request.path === DIVISION_PATH) {
      const view = this.view(identity);
      if (view) return { status: 200, body: view };
    }
    if (request.method === "POST" && request.path === INSTRUCTION_PATH)
      return { status: 201, body: this.instruct(identity, request.body) };
    throw new HostError(404, "Unknown participant endpoint.");
  }

  private instruct(identity: ParticipantIdentity, body: unknown): TeamDivisionView | undefined {
    const { team, actor } = identity;
    if (team.division !== "ai")
      throw new HostError(404, "Only the AI division has an instruction.");
    if (actor !== "human")
      throw new HostError(403, "Only a person can send the instruction.", "division_forbidden");
    const instruction = instructionText(object(body).text);
    this.store.transaction(() => {
      // Decide inside the transaction: the start or another send may have come first.
      if (!this.beforeStart(this.store.event(team.eventId)))
        throw new HostError(
          409,
          "The event has started, so no instruction can be sent.",
          "instruction_closed",
        );
      if (
        !this.store.putDivisionInstruction(
          team.teamId,
          new Date(this.now()).toISOString(),
          instruction,
        )
      )
        throw new HostError(
          409,
          "This team already sent its one instruction.",
          "instruction_already_sent",
        );
    });
    return this.view(identity);
  }

  private beforeStart(event: HostedEvent): boolean {
    return !hasStarted(event, this.now()) && !scoringEnded(event);
  }

  private instruction(
    { team, actor }: ParticipantIdentity,
    event: HostedEvent,
  ): DivisionInstructionView {
    const sent = this.store.divisionInstruction(team.teamId);
    const readable = actor === "human" || hasStarted(event, this.now());
    return {
      ...(sent ? { sentAt: sent.sentAt } : {}),
      ...(sent && readable ? { text: sent.text } : {}),
      open: !sent && actor === "human" && this.beforeStart(event),
    };
  }

  view(identity: ParticipantIdentity): TeamDivisionView | undefined {
    const { team, actor, readOnly } = identity;
    const event = this.store.event(team.eventId);
    if (!team.division || !event.divisions) return undefined;
    return {
      ...event.divisions,
      division: team.division,
      actor,
      readOnly,
      ...(team.division === "ai" ? { instruction: this.instruction(identity, event) } : {}),
      recovery: this.recovery(event, team).map(
        ({ problemId, verdict, healthyMinutes, requiredMinutes }) => ({
          problemId,
          verdict,
          healthyMinutes,
          requiredMinutes,
        }),
      ),
    };
  }

  /** What the organizer sees of one team, apart from its credentials. */
  organizerView(
    event: HostedEvent,
    team: Team,
  ):
    | { division: TeamDivision; instructionSentAt?: string; recovery: RecoveryJudgement[] }
    | undefined {
    if (!team.division || !event.divisions) return undefined;
    const sentAt = this.store.divisionInstruction(team.teamId)?.sentAt;
    return {
      division: team.division,
      ...(sentAt ? { instructionSentAt: sentAt } : {}),
      recovery: this.recovery(event, team),
    };
  }

  recovery(event: HostedEvent, team: Team): RecoveryJudgement[] {
    const minutes = finishedMinutes(event, this.now());
    const judgements: RecoveryJudgement[] = [];
    for (const problem of event.problems) {
      const definition = recoveryDefinition(problem);
      if (!definition) continue;
      const { problemId } = problem;
      const judgement = judgeRecovery({
        problemId,
        services: definition.endpoints.map((endpoint) => endpoint.slot),
        minutes,
        observations: minutes
          ? this.store
              .uptimeObservations(
                event.eventId,
                team.teamId,
                problemId,
                minutes.firstMinute,
                minutes.lastMinute,
              )
              .map(recoveryObservation)
          : [],
      });
      judgements.push(judgement);
    }
    return judgements;
  }
}
