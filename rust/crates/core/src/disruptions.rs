//! One host process owns durable disruption requests and polls only the retained command targets.
//!
//! An injection is recorded before it is sent. Whatever its submission answers, the revert keeps
//! its ownership until the revert command is observed to finish.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse, Query};
use crate::cloud::StackUnit;
use crate::db::{SqlValue, text};
use crate::disruption_catalog::{
    Disruption, Effect, Trigger, current_phase, declared_disruptions, disruption_parameters,
    pin_disruption, unsupported_disruption,
};
use crate::domain::HostingDomain;
use crate::engine::{
    ActionKind, AssertCurrent, Discovery, DisruptionAdapter, DisruptionTarget, Observation,
    Submission,
};
use crate::error::{Fault, Result, refuse_as};
use crate::js::{self, Num, insert_some, iso, locale_compare, sha256_hex};
use crate::model::{HostedEvent, Job, JobStatus, Problem, Team, assert_playing, checked_authority};
use crate::platform::random_below;
use crate::progression::present;
use crate::reconcile::Next;
use crate::store::{HostStore, OrganizerPrincipal};
use crate::uptime::uptime_generation;
use crate::{bail, params};

const MINUTE_MS: i64 = 60_000;
/// An injection later than this is skipped: a stopped host never catches up on faults.
const LATE_MS: i64 = 30_000;
/// A declaration cannot take points for longer.
const LONGEST_PENALTY_MS: i64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Scope {
    All,
    Team,
    RandomN,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Timing {
    #[default]
    Immediate,
    Scheduled,
    Recurring,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FireRequest {
    disruption_id: String,
    problem_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    parameters: Option<Map<String, Value>>,
    scope: Scope,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    target_team_ids: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    random_count: Option<i64>,
    request_id: String,
    #[serde(default)]
    timing: Timing,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    after_minutes: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    interval_minutes: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    max_fires: Option<i64>,
}

impl FireRequest {
    fn valid(&self) -> bool {
        let sized = |value: &str, min, max| (min..=max).contains(&js::length(value));
        let within = |value: Option<i64>, max| value.is_none_or(|value| (1..=max).contains(&value));
        let targets = self.target_team_ids.as_deref().unwrap_or(&[]);
        let recurring = self.timing == Timing::Recurring;
        sized(&self.disruption_id, 1, 64)
            && sized(&self.problem_id, 1, 128)
            && sized(&self.request_id, 8, 128)
            && targets.len() <= 200
            && targets.iter().all(|id| sized(id, 1, 128))
            && within(self.random_count, 200)
            && within(self.after_minutes, 1440)
            && within(self.interval_minutes, 1440)
            && within(self.max_fires, 60)
            && (self.timing == Timing::Scheduled) == self.after_minutes.is_some()
            && recurring == self.interval_minutes.is_some()
            && recurring == self.max_fires.is_some()
            && (self.scope == Scope::Team) != targets.is_empty()
            && (self.scope == Scope::RandomN) == self.random_count.is_some()
    }
    fn parse(body: Option<&Value>) -> Option<Self> {
        serde_json::from_value::<Self>(body?.clone())
            .ok()
            .filter(Self::valid)
    }
    /// Independent of the key order and number spelling of the request.
    fn fingerprint(&self) -> Result<String> {
        Ok(sha256_hex(
            canonical(&serde_json::to_value(self)?).to_string(),
        ))
    }
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(entries) => entries.iter().map(canonical).collect(),
        Value::Object(entries) => {
            let mut entries: Vec<_> = entries.iter().collect();
            entries.sort_by(|(left, _), (right, _)| locale_compare(left, right));
            entries
                .into_iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect()
        }
        value => value.clone(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    event_id: String,
    request_id: String,
    fingerprint: String,
    input: FireRequest,
    audit_id: String,
    fired_by: String,
    fired_at: String,
    target_team_ids: Vec<String>,
    parameters: Map<String, Value>,
    due_at: i64,
    ends_at: i64,
    cancelled: bool,
    /// Why a condition of the problem could not fire it. Nothing was sent then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal: Option<String>,
    /// Legacy metadata is preserved unchanged; it has no role in runtime recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted_audit: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Operation {
    key: String,
    sent_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Skipped,
    Failed,
    Injecting,
    InjectPending,
    InjectUnknown,
    RevertDue,
    Reverting,
    RevertPending,
    RecoveryRequired,
    RevertCommandCompleted,
    /// Points are taken, and no command belongs to it.
    PenaltyApplied,
}

impl Status {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Skipped | Self::Failed | Self::RevertCommandCompleted | Self::PenaltyApplied
        )
    }
}

/// Points that every scored minute of the team loses until the penalty ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Penalty {
    disruption_id: String,
    points: Num,
    duration_seconds: Num,
    /// It begins with the injection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<i64>,
}

impl Penalty {
    fn begun(&self, now: i64) -> Self {
        Self {
            until: Some(now + (self.duration_seconds.0 * 1000.0) as i64),
            ..self.clone()
        }
    }
}

/// One team's one injection. Which optional members a status owns is fixed by
/// [`Execution::normalized`], so a member left from an earlier status is never read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Execution {
    id: String,
    event_id: String,
    request_id: String,
    tick: i64,
    team_id: String,
    due_at: i64,
    target: DisruptionTarget,
    updated_at: i64,
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inject: Option<Operation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revert_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inject_outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revert: Option<Operation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    penalty: Option<Penalty>,
}

impl Execution {
    fn normalized(mut self) -> Result<Self> {
        use Status::{
            Failed, InjectUnknown, PenaltyApplied, Queued, RecoveryRequired,
            RevertCommandCompleted, RevertDue, RevertPending, Reverting, Skipped,
        };
        let sent = !matches!(self.status, Queued | Skipped | Failed | PenaltyApplied);
        let reverting = matches!(
            self.status,
            Reverting | RevertPending | RevertCommandCompleted
        );
        let explained = matches!(
            self.status,
            Skipped | Failed | InjectUnknown | RecoveryRequired
        );
        if !sent {
            (self.inject, self.revert_at) = (None, None);
        }
        if !reverting && self.status != RecoveryRequired {
            self.revert = None;
        }
        if !explained {
            self.reason = None;
        }
        if self.status != RevertDue {
            self.inject_outcome = None;
        }
        let complete = (!sent || (self.inject.is_some() && self.revert_at.is_some()))
            && (!reverting || self.revert.is_some())
            && (!explained || self.reason.is_some());
        if complete {
            Ok(self)
        } else {
            Err(Fault::internal("Stored disruption is invalid."))
        }
    }
    fn with(&self, status: Status, reason: Option<&str>) -> Self {
        Self {
            status,
            reason: reason.map(str::to_owned),
            ..self.clone()
        }
    }
}

pub(crate) fn create_tables(store: &HostStore) -> Result<()> {
    store.database.exec(
        "CREATE TABLE IF NOT EXISTS host_disruption_requests (
          event_id TEXT NOT NULL REFERENCES host_events(id), request_id TEXT NOT NULL,
          body TEXT NOT NULL, PRIMARY KEY(event_id, request_id)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS host_disruption_executions (
          id TEXT PRIMARY KEY, event_id TEXT NOT NULL, request_id TEXT NOT NULL,
          terminal INTEGER NOT NULL, due_at INTEGER NOT NULL, body TEXT NOT NULL,
          FOREIGN KEY(event_id,request_id) REFERENCES host_disruption_requests(event_id,request_id)
        ) STRICT;
        CREATE INDEX IF NOT EXISTS host_disruption_due ON host_disruption_executions(terminal,due_at);",
    )
}

/// The disruption rows of the host database.
impl HostingDomain {
    fn disruption_requests(&self, event_id: &str) -> Result<Vec<Request>> {
        self.store
            .database
            .query(
                "SELECT body FROM host_disruption_requests WHERE event_id=? ORDER BY rowid DESC",
                params![event_id],
            )?
            .iter()
            .map(|row| Ok(serde_json::from_str(text(row, 0)?)?))
            .collect()
    }
    fn disruption_request(&self, event_id: &str, request_id: &str) -> Result<Option<Request>> {
        let rows = self.store.database.query(
            "SELECT body FROM host_disruption_requests WHERE event_id=? AND request_id=?",
            params![event_id, request_id],
        )?;
        rows.first()
            .map(|row| Ok(serde_json::from_str(text(row, 0)?)?))
            .transpose()
    }
    fn put_disruption_request(&self, request: &Request) -> Result<()> {
        self.store.database.query(
            "INSERT INTO host_disruption_requests(event_id,request_id,body) VALUES(?,?,?) ON CONFLICT(event_id,request_id) DO UPDATE SET body=excluded.body",
            params![&request.event_id, &request.request_id, serde_json::to_string(request)?],
        )?;
        Ok(())
    }
    fn put_execution(&self, row: &Execution) -> Result<()> {
        self.store.database.query(
            "INSERT INTO host_disruption_executions(id,event_id,request_id,terminal,due_at,body) VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET terminal=excluded.terminal,due_at=excluded.due_at,body=excluded.body",
            params![
                &row.id,
                &row.event_id,
                &row.request_id,
                row.status.terminal(),
                row.due_at,
                serde_json::to_string(&row.clone().normalized()?)?
            ],
        )?;
        Ok(())
    }
    fn executions(&self, filter: &str, params: &[SqlValue]) -> Result<Vec<Execution>> {
        let sql = format!(
            "SELECT body FROM host_disruption_executions WHERE {filter} ORDER BY due_at, rowid"
        );
        let rows = self.store.database.query(&sql, params)?;
        rows.iter()
            .map(|row| serde_json::from_str::<Execution>(text(row, 0)?)?.normalized())
            .collect()
    }
    fn event_executions(&self, event_id: &str) -> Result<Vec<Execution>> {
        self.executions("event_id=?", params![event_id])
    }
    /// What every scored minute of this deployment loses at the moment. A disruption that was
    /// injected again before its penalty ended takes its points once.
    pub(crate) fn disruption_penalty(&self, job: &Job) -> Result<f64> {
        let now = self.now();
        let rows = self.executions(
            "event_id=? AND due_at>?",
            params![&job.event_id, now - LONGEST_PENALTY_MS - LATE_MS],
        )?;
        // One that is just being sent costs nothing yet: it may still be refused.
        let begun = |row: &&Execution| row.status != Status::Injecting;
        let penalties = rows.iter().filter(|row| row.target.job_id == job.job_id);
        let penalties = penalties.filter(begun);
        let penalties = penalties.filter_map(|row| row.penalty.as_ref());
        let current: BTreeMap<&str, f64> = penalties
            .filter(|penalty| penalty.until.is_some_and(|until| until > now))
            .map(|penalty| (penalty.disruption_id.as_str(), penalty.points.0))
            .collect();
        Ok(current.values().sum())
    }
    fn active_executions(&self) -> Result<Vec<Execution>> {
        self.executions("terminal=0", params![])
    }
    fn save_execution(&self, row: Execution) -> Result<()> {
        self.put_execution(&Execution {
            updated_at: self.now(),
            ..row
        })
    }
}

/// The organizer's disruption endpoints.
impl HostingDomain {
    pub(crate) fn disruption_route(
        &self,
        event: &HostedEvent,
        parts: &[&str],
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<ApiResponse> {
        match (request.method.as_str(), parts) {
            ("GET", []) => {
                let mut entries = Vec::new();
                for problem in &event.problems {
                    for disruption in declared_disruptions(problem)?.0 {
                        let unavailable = self.unsupported(problem, &disruption)?;
                        let mut view = serde_json::to_value(&disruption)?;
                        if let Some(view) = view.as_object_mut() {
                            view.entry("description").or_insert_with(|| "".into());
                            insert_some(view, "unavailableReason", unavailable);
                        }
                        entries
                            .push(json!({ "problemId": problem.problem_id, "disruption": view }));
                    }
                }
                Ok(ApiResponse::ok(json!({ "entries": entries })))
            }
            ("POST", ["fire"]) => {
                let Some(input) = FireRequest::parse(request.body.as_ref()) else {
                    bail!(400, "invalid_disruption_request" => "Invalid disruption request.");
                };
                let by = principal.auth_method();
                let row = self
                    .store
                    .transaction(|| self.enqueue(event, input, by, None))?;
                Ok(ApiResponse::new(
                    202,
                    json!({
                        "auditId": row.audit_id,
                        "firedAt": row.fired_at,
                        "affectedTeamIds": row.target_team_ids,
                        "status": "accepted",
                    }),
                ))
            }
            ("GET", ["audit"]) => Ok(ApiResponse::ok(
                self.disruption_audit(event, &request.query)?,
            )),
            ("GET", ["recurring"]) => self.recurring_disruptions(event),
            ("POST", ["recurring", request_id, "cancel"]) => {
                self.store
                    .transaction(|| self.cancel_disruption(event, request_id))?;
                Ok(ApiResponse::ok(json!({ "ok": true })))
            }
            _ => bail!(404, "Unknown disruption endpoint."),
        }
    }

    fn recurring_disruptions(&self, event: &HostedEvent) -> Result<ApiResponse> {
        let executions = self.event_executions(&event.event_id)?;
        let queued: HashSet<&str> = executions
            .iter()
            .filter(|row| row.status == Status::Queued)
            .map(|row| row.request_id.as_str())
            .collect();
        let mut items = Vec::new();
        for row in self.disruption_requests(&event.event_id)? {
            if row.cancelled
                || row.input.timing != Timing::Recurring
                || !queued.contains(row.request_id.as_str())
            {
                continue;
            }
            let mut item = serde_json::to_value(&row.input)?;
            if let Some(item) = item.as_object_mut() {
                item.insert("firedBy".into(), row.fired_by.into());
                item.insert("firedAt".into(), row.fired_at.into());
                item.insert("affectedTeamIds".into(), json!(row.target_team_ids));
                item.insert("endsAt".into(), iso(row.ends_at).into());
            }
            items.push(item);
        }
        Ok(ApiResponse::ok(json!({ "items": items })))
    }

    fn cancel_disruption(&self, event: &HostedEvent, request_id: &str) -> Result<()> {
        let Some(row) = self.disruption_request(&event.event_id, request_id)? else {
            bail!(404, "Disruption request not found.");
        };
        self.put_disruption_request(&Request {
            cancelled: true,
            ..row
        })?;
        for execution in self.event_executions(&event.event_id)? {
            if execution.request_id == request_id && execution.status == Status::Queued {
                let reason = "The organizer cancelled this request.";
                self.save_execution(execution.with(Status::Skipped, Some(reason)))?;
            }
        }
        Ok(())
    }

    fn disruption_audit(&self, event: &HostedEvent, query: &Query) -> Result<Value> {
        let limit = js::text_integer(query.get("limit").unwrap_or("50"));
        let cursor = js::text_integer(query.get("cursor").unwrap_or("0"));
        let (Some(limit), Some(offset)) = (
            limit
                .filter(|limit| (1..=200).contains(limit))
                .and_then(|n| usize::try_from(n).ok()),
            cursor.and_then(|cursor| usize::try_from(cursor).ok()),
        ) else {
            bail!(400, "Invalid history pagination.");
        };
        let requests = self.disruption_requests(&event.event_id)?;
        let mut executions: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for row in self.event_executions(&event.event_id)? {
            executions
                .entry(row.request_id.clone())
                .or_default()
                .push(execution_view(&row));
        }
        let total = requests.len();
        let mut items = Vec::new();
        for row in requests.into_iter().skip(offset).take(limit) {
            let mut item = serde_json::to_value(&row.input)?;
            let refused = refusal_view(&row);
            if let Some(item) = item.as_object_mut() {
                item.insert("auditId".into(), row.audit_id.into());
                item.insert("firedBy".into(), row.fired_by.into());
                item.insert("firedAt".into(), row.fired_at.into());
                item.insert("targetTeamIds".into(), json!(row.target_team_ids));
                item.insert("parameters".into(), Value::Object(row.parameters));
                item.insert("cancelled".into(), row.cancelled.into());
                item.insert("scheduledFor".into(), iso(row.due_at).into());
                let mut own = executions.remove(&row.request_id).unwrap_or_default();
                own.extend(refused);
                item.insert("executions".into(), own.into());
            }
            items.push(item);
        }
        let mut result = crate::object!({ "items": items });
        if offset + limit < total {
            result.insert("nextCursor".into(), (offset + limit).to_string().into());
        }
        Ok(Value::Object(result))
    }
}

/// A refused request as the one failed injection that it would have been.
fn refusal_view(row: &Request) -> Option<Value> {
    Some(json!({
        "id": row.audit_id,
        "teamId": row.target_team_ids.first()?,
        "tick": 1,
        "status": Status::Failed,
        "dueAt": iso(row.due_at),
        "updatedAt": row.fired_at,
        "reason": row.refusal.as_ref()?,
    }))
}

fn execution_view(row: &Execution) -> Value {
    let mut view = crate::object!({
        "id": row.id,
        "teamId": row.team_id,
        "tick": row.tick,
        "status": row.status,
        "dueAt": iso(row.due_at),
        "updatedAt": iso(row.updated_at),
    });
    let command = if row.status == Status::RevertCommandCompleted {
        Some("The revert command completed. Frontend health has not been verified.")
    } else {
        row.reason.as_deref()
    };
    let penalty = row.penalty.as_ref().and_then(|penalty| {
        let (points, until) = (js::to_text(&penalty.points.into()), iso(penalty.until?));
        Some(format!(
            "Every scored minute until {until} earns {points} points less."
        ))
    });
    let reasons: Vec<&str> = command.into_iter().chain(penalty.as_deref()).collect();
    if !reasons.is_empty() {
        view.insert("reason".into(), reasons.join(" ").into());
    }
    insert_some(&mut view, "revertAt", row.revert_at.map(iso));
    Value::Object(view)
}

fn short_digest(value: String) -> String {
    js::truncate(&sha256_hex(value), 32)
}

impl Request {
    /// One without targets, parameters or a repetition.
    fn new(
        event: &HostedEvent,
        input: FireRequest,
        fired_by: &str,
        (now, due_at): (i64, i64),
    ) -> Result<Self> {
        Ok(Self {
            event_id: event.event_id.clone(),
            request_id: input.request_id.clone(),
            fingerprint: input.fingerprint()?,
            audit_id: short_digest(format!("{}:{}", event.event_id, input.request_id)),
            input,
            fired_by: fired_by.to_owned(),
            fired_at: iso(now),
            target_team_ids: Vec::new(),
            parameters: Map::new(),
            due_at,
            ends_at: due_at,
            cancelled: false,
            refusal: None,
            accepted_audit: None,
        })
    }
}

/// Accepting a request pins every target before anything is sent.
impl HostingDomain {
    fn disruption_teams(&self, event: &HostedEvent, input: &FireRequest) -> Result<Vec<Team>> {
        let mut teams = self.store.teams(&event.event_id)?;
        teams.sort_by(|left, right| locale_compare(&left.team_id, &right.team_id));
        match input.scope {
            Scope::All => {}
            Scope::Team => {
                let targets = input.target_team_ids.as_deref().unwrap_or(&[]);
                let selected: HashSet<&String> = targets.iter().collect();
                teams.retain(|team| selected.contains(&team.team_id));
                if selected.len() != targets.len() || teams.len() != selected.len() {
                    bail!(400, "invalid_targets" => "Targets must be distinct teams in this event.");
                }
            }
            Scope::RandomN => {
                let count = usize::try_from(input.random_count.unwrap_or(0)).unwrap_or(0);
                if count > teams.len() {
                    bail!(400, "invalid_targets" => "The random target count exceeds this event's teams.");
                }
                for index in (1..teams.len()).rev() {
                    let bound = u32::try_from(index + 1).unwrap_or(u32::MAX);
                    teams.swap(index, random_below(&*self.platform, bound) as usize);
                }
                teams.truncate(count);
            }
        }
        Ok(teams)
    }

    /// Why this host cannot run this declaration of the problem, if it cannot.
    fn unsupported(
        &self,
        problem: &Problem,
        declaration: &Disruption,
    ) -> Result<Option<&'static str>> {
        let adapter = self.engine.disruption_adapter();
        let runs = |kind| match &adapter {
            Some(adapter) => adapter.runs(kind),
            None => kind == ActionKind::SsmRunCommand,
        };
        unsupported_disruption(problem, declaration, &runs)
    }

    fn enqueue(
        &self,
        event: &HostedEvent,
        input: FireRequest,
        fired_by: &str,
        trigger_due_at: Option<i64>,
    ) -> Result<Request> {
        if let Some(existing) = self.disruption_request(&event.event_id, &input.request_id)? {
            if existing.fingerprint != input.fingerprint()? {
                bail!(409, "request_conflict" => "This request ID was already used for a different payload.");
            }
            return Ok(existing);
        }
        let now = self.now();
        assert_playing(event, now)?;
        if self.engine.disruption_adapter().is_none() {
            bail!(503, "aws_not_configured" => "AWS disruptions are not configured.");
        }
        let unknown = || {
            refuse_as(
                404,
                "This disruption is not declared by the event's pinned problem.",
                "unknown_disruption",
            )
        };
        let problem = event.problem(&input.problem_id).ok_or_else(unknown)?;
        let declaration = declared_disruptions(problem)?
            .0
            .into_iter()
            .find(|entry| entry.id == input.disruption_id)
            .ok_or_else(unknown)?;
        if let Some(kind) = self.unsupported(problem, &declaration)? {
            let message = "This declaration cannot inject a recoverable host disruption.";
            return Err(refuse_as(422, message, kind));
        }
        let empty = Map::new();
        let parameters =
            disruption_parameters(&declaration, input.parameters.as_ref().unwrap_or(&empty))?;
        let teams = self.disruption_teams(event, &input)?;
        if teams.is_empty() {
            bail!(409, "no_targets" => "The disruption has no target teams.");
        }
        let mut targets = Vec::with_capacity(teams.len());
        for team in &teams {
            let job = self
                .store
                .job_id(&event.event_id, &team.team_id, &problem.problem_id)?;
            let Some(job_id) = job else {
                bail!(409, "no_deployment" => "A target has no deployment.");
            };
            let job = self.store.job(&job_id)?;
            self.assert_battle_ready(&job)?;
            targets.push(pin_disruption(
                problem,
                &declaration,
                &parameters,
                team,
                &job,
            )?);
        }
        let penalty = declaration.effect.map(|effect| match effect {
            Effect::Penalty {
                points,
                duration_seconds,
            } => Penalty {
                disruption_id: declaration.id.clone(),
                points,
                duration_seconds,
                until: None,
            },
        });
        let recurring = input.timing == Timing::Recurring;
        let interval = if recurring {
            input.interval_minutes.unwrap_or(1) * MINUTE_MS
        } else {
            0
        };
        let count = if recurring {
            input.max_fires.unwrap_or(1)
        } else {
            1
        };
        let due_at = trigger_due_at.unwrap_or_else(|| match input.timing {
            Timing::Scheduled => now + input.after_minutes.unwrap_or(1) * MINUTE_MS,
            Timing::Immediate | Timing::Recurring => now + interval,
        });
        let row = Request {
            target_team_ids: teams.into_iter().map(|team| team.team_id).collect(),
            parameters,
            ends_at: due_at + interval * (count - 1),
            ..Request::new(event, input, fired_by, (now, due_at))?
        };
        self.put_disruption_request(&row)?;
        for tick in 1..=count {
            for target in &targets {
                let team = &target.team_id;
                self.put_execution(&Execution {
                    id: short_digest(format!("{}:{}:{tick}:{team}", row.event_id, row.request_id)),
                    event_id: row.event_id.clone(),
                    request_id: row.request_id.clone(),
                    tick,
                    team_id: team.clone(),
                    due_at: due_at + (tick - 1) * interval,
                    target: target.clone(),
                    updated_at: now,
                    status: Status::Queued,
                    reason: None,
                    inject: None,
                    revert_at: None,
                    inject_outcome: None,
                    revert: None,
                    penalty: penalty.clone(),
                })?;
            }
        }
        Ok(row)
    }

    /// The terminal gate uses initial service readiness. Never disrupt a guest before it.
    fn battle_ready(&self, job: &Job) -> Result<bool> {
        if !self.engine.requires_guest_readiness(job)? {
            return Ok(true);
        }
        let state = self
            .store
            .uptime_state(&job.event_id, &job.team_id, &job.problem_id)?;
        Ok(state.generation.as_deref() == Some(&uptime_generation(job))
            && state.ready_at.is_some_and(|at| at != 0))
    }

    fn assert_battle_ready(&self, job: &Job) -> Result<()> {
        if self.battle_ready(job)? {
            return Ok(());
        }
        Err(refuse_as(
            409,
            "The Simulator guest must begin scoring before a disruption can be scheduled or injected.",
            "guest_not_ready",
        ))
    }

    /// Whether the pinned generation still exists and, to inject, play still allows it.
    fn assert_disruption_target(
        &self,
        target: &DisruptionTarget,
        request_id: &str,
        injecting: bool,
    ) -> Result<()> {
        let job = self.store.job(&target.job_id)?;
        let team = self.store.team(&target.team_id)?;
        let deployed = checked_authority(StackUnit::of(&job)?.simulator_authority.as_ref())?;
        let current = team.aws.as_ref().is_some_and(|aws| {
            aws.simulator_authority == target.simulator_authority
                && aws.account_id == target.account_id
                && format!("arn:aws:iam::{}:role/{}", aws.account_id, aws.role_name)
                    == target.role_arn
        });
        if !current
            || deployed != target.simulator_authority
            || job.event_id != target.event_id
            || job.team_id != target.team_id
            || sha256_hex(job.unit.as_deref().unwrap_or("")) != target.unit_hash
            || job.deployed_at != Some(target.deployed_at)
            || job.operation.is_some()
        {
            bail!(409, "stale_target" => "The original deployment generation is unavailable.");
        }
        if injecting {
            let request = self.disruption_request(&target.event_id, request_id)?;
            if request.is_none_or(|request| request.cancelled) || job.status != JobStatus::Complete
            {
                bail!(409, "cancelled" => "The disruption can no longer inject.");
            }
            assert_playing(&self.store.event(&target.event_id)?, self.now())?;
            self.assert_battle_ready(&job)?;
        }
        Ok(())
    }

    /// Called inside the same SQLite transaction as the score/phase transition that caused it.
    pub(crate) fn capture_triggers(&self, event: &HostedEvent) -> Result<()> {
        if assert_playing(event, self.now()).is_err() || self.engine.disruption_adapter().is_none()
        {
            return Ok(());
        }
        for job in self.store.event_jobs(&event.event_id)? {
            let Some(problem) = event.problem(&job.problem_id) else {
                continue;
            };
            let deployed_at = job.deployed_at.filter(|at| *at != 0 && job.linkable());
            let Some(deployed_at) = deployed_at else {
                continue;
            };
            if job.definition == problem.definition && self.battle_ready(&job)? {
                self.capture_job_triggers(event, problem, &job, deployed_at)?;
            }
        }
        Ok(())
    }

    fn capture_job_triggers(
        &self,
        event: &HostedEvent,
        problem: &Problem,
        job: &Job,
        deployed_at: i64,
    ) -> Result<()> {
        let (disruptions, phases) = declared_disruptions(problem)?;
        let score = self.store.team(&job.team_id)?.score.0;
        let elapsed_min = (self.now() - deployed_at) as f64 / MINUTE_MS as f64;
        let phase = current_phase(&phases, elapsed_min);
        for declaration in &disruptions {
            let matched = declaration
                .triggers
                .iter()
                .flatten()
                .find(|trigger| trigger.matches(score, elapsed_min, phase));
            let Some(trigger) = matched else { continue };
            let identity = format!(
                "{}:{deployed_at}:{}:{}",
                job.job_id,
                sha256_hex(job.unit.as_deref().unwrap_or("")),
                declaration.id
            );
            let request_id = format!("trigger-{}", js::truncate(&sha256_hex(identity), 48));
            if self
                .disruption_request(&event.event_id, &request_id)?
                .is_some()
                || self.unsupported(problem, declaration)?.is_some()
            {
                continue;
            }
            let at = |minutes: js::Num| deployed_at + (minutes.0 * MINUTE_MS as f64) as i64;
            let due_at = match (trigger, phase) {
                (Trigger::AfterDeploy { after_minutes }, _) => at(*after_minutes),
                (Trigger::PhaseEntered { .. }, Some(phase)) => at(phase.after_minutes),
                _ => self.now(),
            };
            let recurrence = declaration.recurrence;
            let input = FireRequest {
                disruption_id: declaration.id.clone(),
                problem_id: job.problem_id.clone(),
                parameters: Some(declaration.parameters.clone().unwrap_or_default()),
                scope: Scope::Team,
                target_team_ids: Some(vec![job.team_id.clone()]),
                random_count: None,
                request_id,
                timing: recurrence.map_or(Timing::Immediate, |_| Timing::Recurring),
                after_minutes: None,
                interval_minutes: recurrence.map(|each| each.interval_minutes),
                max_fires: recurrence.map(|each| each.max_fires),
            };
            let by = format!("metadata:{}", trigger.kind());
            match self.enqueue(event, input.clone(), &by, Some(due_at)) {
                // The score that met the condition counts all the same, and so do the others.
                Err(Fault::Host(refusal)) if refusal.status < 500 => {
                    self.put_disruption_request(&Request {
                        target_team_ids: vec![job.team_id.clone()],
                        parameters: input.parameters.clone().unwrap_or_default(),
                        refusal: Some(refusal.message),
                        ..Request::new(event, input, &by, (self.now(), due_at))?
                    })?;
                }
                fired => drop(fired?),
            }
        }
        Ok(())
    }
}

/// Whether one of them could undo or hide what the other did.
fn overlaps(one: &DisruptionTarget, other: &DisruptionTarget) -> bool {
    // What was done to an environment went with it when it was built again.
    if one.simulator_authority != other.simulator_authority
        || (one.job_id == other.job_id && one.deployed_at != other.deployed_at)
    {
        return false;
    }
    let shared = |each| other.resources.contains(each);
    let updates = |target: &DisruptionTarget| target.inject.kind == ActionKind::CfnStackUpdate;
    // An update may replace every resource of its stack.
    let replaced = one.stack_id == other.stack_id && (updates(one) || updates(other));
    let act = !one.resources.is_empty() && !other.resources.is_empty();
    act && (replaced || one.resources.iter().any(shared))
}

/// How long a sent command is given before it is asked about again.
const OBSERVE_MS: i64 = 5_000;
/// How long a revert that was not taken waits before it is sent again.
const RETRY_MS: i64 = 60_000;
const REVERT_LOST: &str = "The original deployment generation is unavailable. Recovery must use its retained resources, never a replacement stack.";

/// Sending and observing commands.
impl HostingDomain {
    pub(crate) fn recover_disruptions(&self) -> Result<()> {
        for row in self.active_executions()? {
            match row.status {
                Status::Queued if row.due_at <= self.now() => {
                    let reason = "The injection became overdue while the host was stopped.";
                    self.save_execution(row.with(Status::Skipped, Some(reason)))?;
                }
                Status::Injecting => {
                    let reason = "The host stopped before the submission result was saved. The injection may still execute.";
                    self.save_execution(row.with(Status::InjectUnknown, Some(reason)))?;
                }
                Status::Reverting => {
                    let reason = "The host stopped before the revert result was saved.";
                    self.save_execution(row.with(Status::RecoveryRequired, Some(reason)))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Fires what the conditions of the problems ask for, and serves everything that is due.
    pub fn disruption_tick(&self) -> Result<()> {
        // What is under way is taken back even where a condition cannot be judged.
        self.serve_disruptions()?;
        for event in self.store.events()? {
            self.store.transaction(|| self.capture_triggers(&event))?;
        }
        self.serve_disruptions()
    }

    /// Starts to serve every environment on its own, unless an earlier start still does: an
    /// account that answers slowly must not make the others miss their time.
    pub(crate) fn serve_disruptions(&self) -> Result<()> {
        let rows = self.active_executions()?;
        let due = rows
            .into_iter()
            .filter(|row| self.serve_at(row).is_some_and(|at| at <= self.now()));
        let environments: BTreeSet<String> = due.map(|row| row.target.job_id).collect();
        for id in environments {
            self.attend(
                format!("the disruptions of environment {id}"),
                move |host| async move { host.disrupt_environment(&id).await },
            );
        }
        Ok(())
    }

    /// When a request has something to do next, or nothing if it never will.
    fn serve_at(&self, row: &Execution) -> Option<i64> {
        let now = self.now();
        Some(match row.status {
            Status::Queued => row.due_at,
            Status::RevertDue => row.revert_at.unwrap_or(now),
            Status::RecoveryRequired if self.replaced(&row.target) => return None,
            Status::RecoveryRequired if row.revert.is_none() => row.revert_at.unwrap_or(now),
            _ => now,
        })
    }

    /// Whether the environment is gone for good. Whatever was done to it went with it.
    fn replaced(&self, target: &DisruptionTarget) -> bool {
        let job = self.store.job(&target.job_id);
        job.is_ok_and(|job| {
            job.status == JobStatus::Deleted || job.deployed_at != Some(target.deployed_at)
        })
    }

    /// Whether a sent or requested disruption has to be served now; `next` learns when the others
    /// do. One that cannot be confirmed is still observed, but nobody waits for it any more.
    pub(crate) fn disruptions_due(&self, next: &mut Next) -> Result<bool> {
        let now = self.now();
        let mut due = false;
        for row in self.active_executions()? {
            let Some(at) = self.serve_at(&row) else {
                continue;
            };
            due |= at <= now;
            next.at(match row.status {
                _ if at > now => at,
                Status::RecoveryRequired => now + MINUTE_MS,
                _ => now + OBSERVE_MS,
            });
        }
        Ok(due)
    }

    async fn disrupt_environment(&self, job_id: &str) -> Result<()> {
        let mut rows = self.active_executions()?;
        rows.retain(|row| row.target.job_id == job_id);
        let queued = |row: &Execution| row.status == Status::Queued;
        let (new, begun): (Vec<_>, Vec<_>) = rows.into_iter().partition(queued);
        // Where a new one needs what is under way, that one ends first, so that it no longer
        // owns it.
        let owned = |row: &Execution| {
            begun
                .iter()
                .any(|other| overlaps(&other.target, &row.target))
        };
        let (later, mut first): (Vec<_>, Vec<_>) = new.into_iter().partition(owned);
        first.extend(begun);
        self.step_all(first).await?;
        self.step_all(later).await
    }

    /// What a step claims is saved before it waits for anything, so the others see it.
    async fn step_all(&self, rows: Vec<Execution>) -> Result<()> {
        let steps = rows.into_iter().map(|row| self.step_disruption(row));
        join_all(steps).await.into_iter().collect()
    }

    async fn step_disruption(&self, row: Execution) -> Result<()> {
        match row.status {
            Status::Injecting => {
                let reason = "Submission was interrupted; the command may still execute.";
                return self.save_execution(row.with(Status::InjectUnknown, Some(reason)));
            }
            Status::Reverting => {
                let reason = "Revert submission was interrupted.";
                return self.save_execution(row.with(Status::RecoveryRequired, Some(reason)));
            }
            Status::Queued => return self.inject(row).await,
            _ => {}
        }
        let Some(adapter) = self.engine.disruption_adapter() else {
            return Ok(());
        };
        if self
            .assert_disruption_target(&row.target, &row.request_id, false)
            .is_err()
        {
            // Nothing is written while nothing changes.
            if row.status == Status::RecoveryRequired && row.reason.as_deref() == Some(REVERT_LOST)
            {
                return Ok(());
            }
            return self.save_execution(row.with(Status::RecoveryRequired, Some(REVERT_LOST)));
        }
        match row.status {
            Status::InjectPending | Status::InjectUnknown => {
                self.observe_inject(row, &*adapter).await
            }
            Status::RevertDue if row.revert_at.is_some_and(|at| at <= self.now()) => {
                self.revert(row, &*adapter).await
            }
            Status::RevertPending | Status::RecoveryRequired if row.revert.is_some() => {
                self.observe_revert(row, &*adapter).await
            }
            Status::RecoveryRequired if row.revert_at.is_some_and(|at| at > self.now()) => Ok(()),
            Status::RevertPending | Status::RecoveryRequired => {
                let reason = "The inject command must finish before recovery can be claimed.";
                self.observe_inject(row.with(Status::InjectUnknown, Some(reason)), &*adapter)
                    .await
            }
            _ => Ok(()),
        }
    }

    fn assert_target_later(&self, row: &Execution, injecting: bool) -> AssertCurrent {
        let (host, target, request) = (self.weak(), row.target.clone(), row.request_id.clone());
        Rc::new(move || {
            let Some(host) = host.upgrade() else {
                return Err(Fault::internal("The host stopped."));
            };
            host.assert_disruption_target(&target, &request, injecting)
        })
    }

    async fn inject(&self, row: Execution) -> Result<()> {
        let now = self.now();
        if row.due_at > now {
            return Ok(());
        }
        let skip = |reason| self.save_execution(row.with(Status::Skipped, Some(reason)));
        if now - row.due_at > LATE_MS {
            return skip("The injection missed its due time. Catch-up injection is disabled.");
        }
        if self
            .assert_disruption_target(&row.target, &row.request_id, true)
            .is_err()
        {
            return skip("The request was cancelled, play ended, or its deployment changed.");
        }
        let conflict = self.active_executions()?.iter().any(|other| {
            other.id != row.id
                && other.status != Status::Queued
                && overlaps(&other.target, &row.target)
        });
        if conflict {
            return skip("A prior disruption still owns this resource until recovery completes.");
        }
        let penalty = row.penalty.as_ref().map(|penalty| penalty.begun(now));
        if row.target.resources.is_empty() {
            return self.save_execution(Execution {
                penalty,
                ..row.with(Status::PenaltyApplied, None)
            });
        }
        let Some(adapter) = self.engine.disruption_adapter() else {
            let reason = "The host has no AWS disruption adapter.";
            return self.save_execution(row.with(Status::Failed, Some(reason)));
        };
        let inject = Operation {
            key: format!("tc-disrupt-{}-i", row.id),
            sent_at: now,
            operation_id: None,
        };
        let mut injecting = row.with(Status::Injecting, None);
        injecting.inject = Some(inject.clone());
        injecting.penalty = penalty;
        injecting.revert_at = Some(now + (row.target.after_seconds.0 * 1000.0) as i64);
        self.save_execution(injecting.clone())?;
        let current = self.assert_target_later(&row, true);
        let sent = adapter
            .submit(&row.target, &row.target.inject, &inject.key, current)
            .await;
        self.save_execution(match sent {
            Submission::Rejected { reason } => row.with(Status::Failed, Some(&reason)),
            Submission::Unknown { reason } => injecting.with(Status::InjectUnknown, Some(&reason)),
            Submission::Accepted { operation_id } => Execution {
                inject: Some(Operation {
                    operation_id: Some(operation_id),
                    ..inject
                }),
                ..injecting.with(Status::InjectPending, None)
            },
        })
    }

    /// The known or rediscovered command, or why it is still unknown.
    async fn command_id(
        &self,
        row: &Execution,
        operation: &Operation,
        reverting: bool,
        adapter: &dyn DisruptionAdapter,
    ) -> Discovery {
        if let Some(id) = operation.operation_id.as_ref().filter(|id| !id.is_empty()) {
            let operation_id = id.clone();
            return Discovery::Found { operation_id };
        }
        let dispatch = if reverting {
            &row.target.revert
        } else {
            &row.target.inject
        };
        adapter
            .discover(&row.target, dispatch, &operation.key, operation.sent_at)
            .await
    }

    async fn observe_inject(
        &self,
        mut row: Execution,
        adapter: &dyn DisruptionAdapter,
    ) -> Result<()> {
        let Some(inject) = row.inject.clone() else {
            return Ok(());
        };
        let due = |row: &Execution, outcome: &str, revert_at| Execution {
            inject_outcome: Some(outcome.to_owned()),
            revert_at,
            ..row.with(Status::RevertDue, None)
        };
        let id = match self.command_id(&row, &inject, false, adapter).await {
            Discovery::Found { operation_id } => operation_id,
            Discovery::Settled => {
                return self.save_execution(due(&row, "failed", Some(self.now())));
            }
            Discovery::Unknown { reason } => {
                return self.save_execution(row.with(Status::InjectUnknown, Some(&reason)));
            }
        };
        if inject.operation_id.is_none() {
            row.inject = Some(Operation {
                operation_id: Some(id.clone()),
                ..inject
            });
            self.save_execution(row.with(Status::InjectPending, None))?;
        }
        match adapter.observe(&row.target, &id).await {
            Observation::Pending => Ok(()),
            Observation::Completed => self.save_execution(due(&row, "completed", row.revert_at)),
            Observation::Failed { .. } => {
                self.save_execution(due(&row, "failed", Some(self.now())))
            }
            Observation::Unknown { reason } => {
                self.save_execution(row.with(Status::InjectUnknown, Some(&reason)))
            }
        }
    }

    async fn revert(&self, row: Execution, adapter: &dyn DisruptionAdapter) -> Result<()> {
        let revert = Operation {
            key: format!("tc-disrupt-{}-r", row.id),
            sent_at: self.now(),
            operation_id: None,
        };
        let mut reverting = row.with(Status::Reverting, None);
        reverting.revert = Some(revert.clone());
        self.save_execution(reverting.clone())?;
        let current = self.assert_target_later(&row, false);
        let sent = adapter
            .submit(&row.target, &row.target.revert, &revert.key, current)
            .await;
        self.save_execution(match sent {
            // Nothing was sent, so there is nothing to look for: it is sent again.
            Submission::Rejected { reason } => Execution {
                revert: None,
                revert_at: Some(self.now() + RETRY_MS),
                ..reverting.with(Status::RecoveryRequired, Some(&reason))
            },
            Submission::Unknown { reason } => {
                reverting.with(Status::RecoveryRequired, Some(&reason))
            }
            Submission::Accepted { operation_id } => Execution {
                revert: Some(Operation {
                    operation_id: Some(operation_id),
                    ..revert
                }),
                ..reverting.with(Status::RevertPending, None)
            },
        })
    }

    async fn observe_revert(
        &self,
        mut row: Execution,
        adapter: &dyn DisruptionAdapter,
    ) -> Result<()> {
        let Some(revert) = row.revert.clone() else {
            return Ok(());
        };
        let id = match self.command_id(&row, &revert, true, adapter).await {
            Discovery::Found { operation_id } => operation_id,
            Discovery::Settled => {
                return self.save_execution(Execution {
                    revert_at: Some(self.now()),
                    ..row.with(Status::RevertDue, None)
                });
            }
            Discovery::Unknown { reason } => {
                return self.save_execution(row.with(Status::RecoveryRequired, Some(&reason)));
            }
        };
        if revert.operation_id.is_none() {
            row.revert = Some(Operation {
                operation_id: Some(id.clone()),
                ..revert
            });
            self.save_execution(row.with(Status::RevertPending, None))?;
        }
        match adapter.observe(&row.target, &id).await {
            Observation::Pending => Ok(()),
            Observation::Completed => {
                self.save_execution(row.with(Status::RevertCommandCompleted, None))
            }
            Observation::Failed { reason } | Observation::Unknown { reason } => {
                self.save_execution(row.with(Status::RecoveryRequired, Some(&reason)))
            }
        }
    }
}
