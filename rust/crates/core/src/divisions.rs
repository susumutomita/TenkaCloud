//! Issue #3591: one recovery Battle, three divisions that differ only in who may operate.

use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::bail;
use crate::domain::HostingDomain;
use crate::error::Result;
use crate::js::{self, insert_some, iso};
use crate::model::{
    DivisionActor, EventDivisions, Gate, HostedEvent, Problem, TEAM_DIVISIONS, Team, TeamDivision,
    assert_playing, gate, has_started, object, scoring_ended, text,
};
use crate::ports::valid_problem_id;
use crate::recovery::{Judgement, Observation, finished_minutes, judge};
use crate::scoring::uptime_definition;

pub const DIVISION_PATH: &str = "/portal/me/division";
const INSTRUCTION_PATH: &str = "/portal/me/division/instruction";
const TEXT_MAX: usize = 120;
pub const INSTRUCTION_MAX: usize = 8000;

/// The signed-in team, which of its credentials signed in, and whether that one may only read.
#[derive(Debug, Clone)]
pub struct ParticipantIdentity {
    pub team: Team,
    pub actor: DivisionActor,
    pub read_only: bool,
}

/// Everything a read-only credential can reach. A path missing here is refused, so a new route
/// stays closed to the AI division's people until someone decides it only reads.
fn reads(request: &ApiRequest) -> bool {
    if request.method != "GET" {
        return false;
    }
    if matches!(
        request.path.as_str(),
        "/portal/me"
            | "/portal/me/division"
            | "/portal/me/score-events"
            | "/portal/me/notifications"
            | "/portal/me/deploy-logs"
            | "/portal/leaderboard"
            | "/portal/leaderboard/score-events"
    ) {
        return true;
    }
    request
        .path
        .strip_prefix("/portal/me/problems/")
        .is_some_and(|rest| {
            let problem = rest
                .strip_suffix("/state")
                .or_else(|| rest.strip_suffix("/endpoints"))
                .unwrap_or(rest);
            valid_problem_id(problem)
        })
}

/// Divisions compare recovery, which the host can observe only in an uptime Battle.
pub fn supports_divisions(problem: &Problem) -> Result<bool> {
    Ok(uptime_definition(&problem.definition)?.is_some_and(|battle| battle.own_server))
}

/// The optional `divisions` of an event request, with the problems it may be combined with.
pub fn event_divisions(
    value: Option<&Value>,
    problems: &[Problem],
) -> Result<Option<EventDivisions>> {
    if value.is_none() {
        return Ok(None);
    }
    let input = object(value)?;
    let divisions = EventDivisions {
        agent_model: text(input.get("agentModel"), "divisions.agentModel", TEXT_MAX)?,
        agent_budget: text(input.get("agentBudget"), "divisions.agentBudget", TEXT_MAX)?,
    };
    for problem in problems {
        if !supports_divisions(problem)? {
            bail!(422, "division_problem_unsupported" => "Divisions need uptime-scored recovery Battles; this problem is not one: {}", problem.problem_id);
        }
    }
    Ok(Some(divisions))
}

/// A team's division and, where an AI agent may operate, that agent's own credential.
pub fn team_division(
    value: Option<&Value>,
    divided: bool,
    issue: impl FnOnce() -> String,
) -> Result<(Option<TeamDivision>, Option<String>)> {
    if !divided {
        if value.is_none() {
            return Ok((None, None));
        }
        bail!(400, "Only an event with divisions can place a team in one.");
    }
    let division = value.and_then(|value| serde_json::from_value(value.clone()).ok());
    match division {
        None => bail!(400, "Choose human, pair or ai as every team's division."),
        Some(TeamDivision::Human) => Ok((division, None)),
        Some(_) => Ok((division, Some(issue()))),
    }
}

/// The viewer's own division first; divisions never share a ranking.
pub fn split_by_division(
    viewer: &Team,
    teams: Vec<Team>,
) -> (Vec<Team>, Vec<(TeamDivision, Vec<Team>)>) {
    let mut others: Vec<(TeamDivision, Vec<Team>)> = TEAM_DIVISIONS
        .iter()
        .filter(|division| viewer.division != Some(**division))
        .map(|division| (*division, Vec::new()))
        .collect();
    let mut own = Vec::new();
    for team in teams {
        if team.division == viewer.division {
            own.push(team);
        } else if let Some((_, group)) = others
            .iter_mut()
            .find(|(division, _)| Some(*division) == team.division)
        {
            group.push(team);
        }
    }
    others.retain(|(_, group)| !group.is_empty());
    (own, others)
}

fn instruction_text(value: Option<&Value>) -> Result<String> {
    let body = value
        .and_then(Value::as_str)
        .unwrap_or("")
        .replace("\r\n", "\n");
    let body = js::trim(&body);
    let printable = body.chars().all(|c| c >= ' ' || c == '\n' || c == '\t');
    if body.is_empty() || !printable || js::length(body) > INSTRUCTION_MAX {
        bail!(400, "invalid_instruction" => "The instruction must be text of 1 to {INSTRUCTION_MAX} characters.");
    }
    Ok(body.to_owned())
}

impl HostingDomain {
    /// An MCP client says so when it signs in. It is refused with a person's key, so an AI tool
    /// is not connected by accident. The host cannot recognise a client that hides what it is.
    pub(crate) fn assert_division_sign_in(
        &self,
        team: &Team,
        actor: DivisionActor,
        body: Option<&Value>,
    ) -> Result<()> {
        let client = body
            .and_then(|body| body.get("client"))
            .and_then(Value::as_str);
        if team.division.is_none() || actor == DivisionActor::Agent || client != Some("mcp") {
            return Ok(());
        }
        bail!(403, "agent_key_required" => "This key is for people. An AI agent signs in with the team's agent key, which the human division does not have.");
    }

    /// Every participant request passes here, and nothing behind it asks again who is calling.
    pub(crate) fn admit(
        &self,
        team: Team,
        actor: DivisionActor,
        request: &ApiRequest,
    ) -> Result<ParticipantIdentity> {
        let read_only = match (team.division, actor) {
            (None | Some(TeamDivision::Human), DivisionActor::Human)
            | (Some(TeamDivision::Pair), _) => false,
            // Neither has an agent key, so an agent here is a record this host did not write.
            (None | Some(TeamDivision::Human), DivisionActor::Agent) => {
                bail!(403, "division_forbidden" => "This credential cannot operate this team.")
            }
            (Some(TeamDivision::Ai), DivisionActor::Agent) => {
                let event = self.store.event(&team.event_id)?;
                let playing = gate(&event, self.now()) == Gate::Ok;
                if !playing && !reads(request) {
                    assert_playing(&event, self.now())?;
                }
                !playing
            }
            (Some(TeamDivision::Ai), DivisionActor::Human) => {
                let instructs = request.method == "POST" && request.path == INSTRUCTION_PATH;
                if !reads(request) && !instructs {
                    bail!(403, "division_read_only" => "In the AI division people only watch. Only the AI agent operates this team.");
                }
                true
            }
        };
        Ok(ParticipantIdentity {
            team,
            actor,
            read_only,
        })
    }

    pub(crate) fn division_route(
        &self,
        identity: &ParticipantIdentity,
        request: &ApiRequest,
    ) -> Result<ApiResponse> {
        if request.method == "GET"
            && request.path == DIVISION_PATH
            && let Some(view) = self.division_view(identity)?
        {
            return Ok(ApiResponse::ok(view));
        }
        if request.method == "POST" && request.path == INSTRUCTION_PATH {
            self.instruct(identity, request.body.as_ref())?;
            let view = self.division_view(identity)?.unwrap_or(Value::Null);
            return Ok(ApiResponse::new(201, view));
        }
        bail!(404, "Unknown participant endpoint.");
    }

    fn instruct(&self, identity: &ParticipantIdentity, body: Option<&Value>) -> Result<()> {
        let team = &identity.team;
        if team.division != Some(TeamDivision::Ai) {
            bail!(404, "Only the AI division has an instruction.");
        }
        if identity.actor != DivisionActor::Human {
            bail!(403, "division_forbidden" => "Only a person can send the instruction.");
        }
        let instruction = instruction_text(object(body)?.get("text"))?;
        self.store.transaction(|| {
            // Decide inside the transaction: the start or another send may have come first.
            if !self.before_start(&self.store.event(&team.event_id)?) {
                bail!(409, "instruction_closed" => "The event has started, so no instruction can be sent.");
            }
            let sent = iso(self.now());
            if !self.store.put_division_instruction(&team.team_id, &sent, &instruction)? {
                bail!(409, "instruction_already_sent" => "This team already sent its one instruction.");
            }
            Ok(())
        })
    }

    fn before_start(&self, event: &HostedEvent) -> bool {
        !has_started(event, self.now()) && !scoring_ended(event)
    }

    fn instruction_view(
        &self,
        identity: &ParticipantIdentity,
        event: &HostedEvent,
    ) -> Result<Value> {
        let sent = self.store.division_instruction(&identity.team.team_id)?;
        let person = identity.actor == DivisionActor::Human;
        let open = sent.is_none() && person && self.before_start(event);
        let mut view = Map::new();
        if let Some((sent_at, text)) = sent {
            view.insert("sentAt".into(), sent_at.into());
            if person || has_started(event, self.now()) {
                view.insert("text".into(), text.into());
            }
        }
        view.insert("open".into(), open.into());
        Ok(Value::Object(view))
    }

    pub(crate) fn division_view(&self, identity: &ParticipantIdentity) -> Result<Option<Value>> {
        let team = &identity.team;
        let event = self.store.event(&team.event_id)?;
        let (Some(division), Some(divisions)) = (team.division, &event.divisions) else {
            return Ok(None);
        };
        let mut view = crate::object!({
            "agentModel": divisions.agent_model,
            "agentBudget": divisions.agent_budget,
            "division": division,
            "actor": identity.actor,
            "readOnly": identity.read_only,
        });
        if division == TeamDivision::Ai {
            view.insert(
                "instruction".into(),
                self.instruction_view(identity, &event)?,
            );
        }
        let recovery: Vec<Value> = self
            .recovery(&event, team)?
            .iter()
            .map(|judgement| Value::Object(judgement.status()))
            .collect();
        view.insert("recovery".into(), json!(recovery));
        Ok(Some(Value::Object(view)))
    }

    /// What the organizer sees of one team, apart from its credentials.
    pub(crate) fn division_organizer_view(
        &self,
        event: &HostedEvent,
        team: &Team,
    ) -> Result<Map<String, Value>> {
        let mut view = Map::new();
        let Some(division) = team.division.filter(|_| event.divisions.is_some()) else {
            return Ok(view);
        };
        view.insert("division".into(), json!(division));
        let sent = self
            .store
            .division_instruction(&team.team_id)?
            .map(|(sent_at, _)| sent_at);
        insert_some(&mut view, "instructionSentAt", sent);
        let recovery: Vec<Value> = self
            .recovery(event, team)?
            .iter()
            .map(|judgement| Value::Object(judgement.evidence()))
            .collect();
        view.insert("recovery".into(), json!(recovery));
        Ok(view)
    }

    pub(crate) fn recovery(&self, event: &HostedEvent, team: &Team) -> Result<Vec<Judgement>> {
        let minutes = finished_minutes(event, self.now());
        let mut judgements = Vec::new();
        for problem in &event.problems {
            let definition = uptime_definition(&problem.definition)?;
            let Some(definition) = definition.filter(|battle| battle.own_server) else {
                continue;
            };
            let services: Vec<String> = definition
                .endpoints
                .into_iter()
                .map(|endpoint| endpoint.slot)
                .collect();
            let observations = match minutes {
                None => Vec::new(),
                Some(minutes) => self
                    .store
                    .uptime_observations(
                        &event.event_id,
                        &team.team_id,
                        &problem.problem_id,
                        minutes.first,
                        minutes.last,
                    )?
                    .iter()
                    .map(Observation::from_row)
                    .collect::<Result<_>>()?,
            };
            judgements.push(judge(&problem.problem_id, &services, minutes, observations));
        }
        Ok(judgements)
    }
}
