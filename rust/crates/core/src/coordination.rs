//! Coordination Battles. Called under the event queue; SQLite commits a match's state and every
//! affected score together.

use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::battle::HostPlugin;
use crate::domain::HostingDomain;
use crate::error::{Result, refuse_as};
use crate::js::{Num, iso, sha256_hex};
use crate::model::{
    EventStatus, Gate, HostedEvent, JobStatus, Problem, Runtime, ScoreEvent, Team, Verdict, gate,
    object,
};
use crate::score::projected_score;
use crate::{bail, fail};

pub const STATE_LIMIT: usize = 2 * 1024 * 1024;
/// A tick that changes no score is written at most this often; `flush` writes the rest.
const FLUSH_INTERVAL_MS: i64 = 5_000;
/// On a shared service every tick is written, and reads advance the clock at most this often.
const SHARED_TICK_MS: i64 = 2_000;

/// How many matches of a Battle are kept, with the current one.
const KEPT_RUNS: usize = 3;
/// What the match is called that began with the event.
const FIRST_RUN: &str = "default";
/// What a move is told that was meant for a match that ended.
const RUN_CHANGED: &str = "coordination_run_changed";

/// Explicit review boundary: adding metadata alone never makes a problem's code executable.
/// The number is how many teams the Battle requires.
pub const REVIEWED_BATTLES: [(&str, Option<usize>); 6] = [
    ("crypto-battle", None),
    // Retained editions of events created before the catalog renamed this battle.
    ("ac26-crypto-battle", None),
    ("forensic-casebook", None),
    ("pi-siege", Some(2)),
    ("session-defense", Some(2)),
    ("tenant-boundary-duel", Some(2)),
];

pub fn is_reviewed_battle(problem_id: &str) -> bool {
    REVIEWED_BATTLES.iter().any(|(id, _)| *id == problem_id)
}

/// Reviewed plugins that the teams of a CloudFormation Battle share beside their own stacks.
const SHARED_PLUGINS: [&str; 1] = ["microservice-migration-battle"];

pub fn shares_a_plugin(problem_id: &str) -> bool {
    SHARED_PLUGINS.contains(&problem_id)
}

/// Whether the teams of an event meet in this problem's plugin.
pub(crate) fn coordinates(problem: &Problem) -> bool {
    let pinned = || {
        problem
            .definition
            .member("digest")
            .is_ok_and(Value::is_string)
    };
    problem.runtime == Some(Runtime::Coordination)
        || (shares_a_plugin(&problem.problem_id) && pinned())
}

/// Rejects an incompatible roster before issuing keys or preparing a match.
pub fn assert_roster(problems: &[Problem], teams: usize) -> Result<()> {
    for problem in problems
        .iter()
        .filter(|p| p.runtime == Some(Runtime::Coordination))
    {
        if let Some(budget) = problem
            .definition
            .member("metadata")?
            .pointer("/interTeamCoordination/stateBudget")
            .filter(|b| !b.is_null())
        {
            let base = crate::js::safe_integer(&budget["baseBytes"]).filter(|value| *value >= 0);
            let each = crate::js::safe_integer(&budget["bytesPerTeam"]).filter(|value| *value >= 1);
            let fits = base.zip(each).is_some_and(|(base, each)| {
                i128::from(base) + i128::from(each) * teams as i128 <= STATE_LIMIT as i128
            });
            if !fits {
                bail!(
                    422,
                    "{} exceeds the local coordination state budget for {teams} teams.",
                    problem.name
                );
            }
        }
        let required = REVIEWED_BATTLES
            .iter()
            .find(|(id, _)| *id == problem.problem_id);
        if let Some((_, Some(required))) = required
            && teams != *required
        {
            bail!(422, "{} requires exactly {required} teams.", problem.name);
        }
    }
    Ok(())
}

/// Server-owned state only. Persisted together with every team's score.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMatch {
    pub state: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_schema_version: Option<i64>,
    pub match_secret: String,
    pub version: i64,
    pub scores: Map<String, Value>,
    /// When the clock last advanced, where several processes share the match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticked_at: Option<i64>,
}

/// The Battle clock a transition runs at; both values already net of scoring-lock pauses.
#[derive(Debug, Clone)]
pub struct MatchClock {
    pub elapsed_ms: i64,
    /// Absent while no end is scheduled.
    pub duration_ms: Option<i64>,
}

impl MatchClock {
    fn timing(&self) -> Option<Value> {
        self.duration_ms
            .map(|duration| json!({ "matchDurationMs": duration }))
    }
}

pub struct Transition {
    pub next: LocalMatch,
    pub deltas: Vec<(String, f64)>,
    pub rejection: Option<String>,
}

/// A pure, disposable transition: a rejected move may still advance the server clock.
pub fn transition(
    plugin: &dyn HostPlugin,
    previous: &LocalMatch,
    team_ids: &[String],
    clock: &MatchClock,
    operation: Option<(&str, &Value)>,
) -> Result<Transition> {
    if !(0..=crate::js::MAX_SAFE_INTEGER).contains(&clock.elapsed_ms) {
        fail!("Invalid match clock.");
    }
    if operation.is_some_and(|(team, _)| !team_ids.iter().any(|id| id == team)) {
        fail!("Team is outside the event roster.");
    }
    let mut state = reconcile(plugin, previous)?;
    if plugin.ticks_on_request() {
        state = plugin.tick(&state, clock.elapsed_ms, clock.timing().as_ref())?;
    }
    let mut rejection = None;
    if let Some((team, operation)) = operation {
        match plugin.dispatch(&state, team, operation)? {
            Ok(next) => state = next,
            Err(reason) => rejection = Some(reason),
        }
    }
    let scores = plugin
        .team_scores(&state)?
        .unwrap_or_else(|| previous.scores.clone());
    if scores.keys().any(|id| !team_ids.contains(id)) {
        fail!("Plugin returned a score outside the event roster.");
    }
    let mut deltas = Vec::with_capacity(team_ids.len());
    for team in team_ids {
        let Some(score) = scores
            .get(team)
            .and_then(Value::as_f64)
            .filter(|s| s.is_finite())
        else {
            fail!("Plugin returned an invalid score.");
        };
        let before = previous
            .scores
            .get(team)
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        deltas.push((team.clone(), score - before));
    }
    Ok(Transition {
        next: LocalMatch {
            state,
            state_schema_version: Some(plugin.state_schema_version()),
            match_secret: previous.match_secret.clone(),
            version: previous.version + 1,
            scores,
            ticked_at: None,
        },
        deltas,
        rejection: rejection.filter(|reason| !reason.is_empty()),
    })
}

/// Issue #3150: a version difference is bridged only by a declared migration; the row is never
/// rebuilt, because that would discard a match in progress.
fn reconcile(plugin: &dyn HostPlugin, previous: &LocalMatch) -> Result<Value> {
    let (row, current) = (
        previous.state_schema_version.unwrap_or(1),
        plugin.state_schema_version(),
    );
    if row == current {
        return Ok(previous.state.clone());
    }
    if row > current {
        fail!("Cannot load match schema: newer_row");
    }
    match plugin.migrate_state(&previous.state, row) {
        Ok(Some(state)) => Ok(state),
        Ok(None) => fail!("Cannot load match schema: missing_migration"),
        Err(_) => fail!("Cannot load match schema: migration_failed"),
    }
}

/// A Battle's match on a host of its own. Authoritative over SQLite, whose exclusive lock admits
/// one host process: a tick's result depends on every earlier tick time, so resuming from an
/// older saved row and ticking straight to now would issue different contracts and scores.
pub(crate) struct MatchRow {
    problem_id: String,
    body: Rc<str>,
    /// What SQLite holds, and since when.
    saved: Option<(Rc<str>, i64)>,
}

/// How a transition is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Save {
    Lazily,
    Now,
    /// As the first one of a match that takes the place of another.
    Anew,
}

struct Authorized {
    team: Team,
    event: HostedEvent,
    problem: Problem,
    /// The request body of a move; `None` for a projection.
    operation: Option<Map<String, Value>>,
}

impl HostingDomain {
    fn plugin(&self, problem: &Problem) -> Result<Rc<dyn HostPlugin>> {
        self.engine.coordination_plugin(problem)
    }

    /// Scoring-lock pauses stop the Battle clock without moving the end, so both subtract them.
    fn match_clock(&self, event: &HostedEvent) -> MatchClock {
        let paused = event.coordination_paused_ms.unwrap_or(0);
        let mut end = event.ends().unwrap_or(i64::MAX);
        if event.scoring_locked
            && let Some(locked) = event
                .scoring_locked_at
                .as_deref()
                .and_then(crate::js::parse_date)
        {
            end = end.min(locked);
        }
        let duration = event
            .starts()
            .zip(event.ends())
            .map(|(start, end)| end - start - paused);
        // Nothing has passed of a match that has no start yet.
        let elapsed = |start: i64| (self.now().min(end) - start - paused).max(0);
        MatchClock {
            elapsed_ms: event.starts().map_or(0, elapsed),
            duration_ms: duration.filter(|duration| *duration > 0),
        }
    }

    fn load_match(&self, event: &HostedEvent, problem: &Problem) -> Result<LocalMatch> {
        if let Some(row) = self.matches.borrow().get(&event.event_id) {
            return Ok(serde_json::from_str(&row.body)?);
        }
        let saved = self
            .store
            .coordination(&event.event_id, &problem.problem_id)?;
        if self.shared() {
            return match saved.filter(|body| !body.is_empty()) {
                Some(body) => Ok(serde_json::from_str(&body)?),
                // Once anybody saw it, every process has to know its secret.
                None => {
                    let created = self.create_match(event, problem)?;
                    let body = serde_json::to_string(&created)?;
                    self.store
                        .put_coordination(&event.event_id, &problem.problem_id, &body)?;
                    Ok(created)
                }
            };
        }
        let (body, saved) = match saved.filter(|body| !body.is_empty()) {
            Some(body) => {
                let body: Rc<str> = body.into();
                (Rc::clone(&body), Some((body, self.now())))
            }
            None => (
                serde_json::to_string(&self.create_match(event, problem)?)?.into(),
                None,
            ),
        };
        let loaded = serde_json::from_str(&body)?;
        let row = MatchRow {
            problem_id: problem.problem_id.clone(),
            body,
            saved,
        };
        self.matches
            .borrow_mut()
            .insert(event.event_id.clone(), row);
        Ok(loaded)
    }

    fn create_match(&self, event: &HostedEvent, problem: &Problem) -> Result<LocalMatch> {
        let teams = self.store.teams(&event.event_id)?;
        assert_roster(std::slice::from_ref(problem), teams.len())?;
        let mut team_ids: Vec<&String> = teams.iter().map(|team| &team.team_id).collect();
        team_ids.sort();
        let names: Map<String, Value> = teams
            .iter()
            .map(|team| (team.team_id.clone(), team.display_name.clone().into()))
            .collect();
        let mut secret = [0_u8; 32];
        self.platform.random(&mut secret);
        let secret = crate::js::hex(&secret);
        let mut context = crate::object!({
            "eventId": event.event_id,
            "teamIds": team_ids,
            "teamNames": names,
        });
        if let Some(duration) = self.match_clock(event).duration_ms {
            context.insert("matchDurationMs".into(), duration.into());
        }
        context.insert("matchSecret".into(), secret.clone().into());
        let plugin = self.plugin(problem)?;
        Ok(LocalMatch {
            state: plugin.initial_state(&Value::Object(context))?,
            state_schema_version: Some(plugin.state_schema_version()),
            match_secret: secret,
            version: 0,
            scores: team_ids
                .iter()
                .map(|id| ((*id).clone(), 0.into()))
                .collect(),
            ticked_at: None,
        })
    }

    /// Writes at once unless it is told to write lazily and nobody scored; then at most once per
    /// [`FLUSH_INTERVAL_MS`].
    fn save_match(
        &self,
        event: &HostedEvent,
        problem: &Problem,
        result: &Transition,
        save: Save,
        receipt: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let now = self.now();
        let body: Rc<str> = if self.shared() {
            let next = LocalMatch {
                ticked_at: Some(now),
                ..result.next.clone()
            };
            serde_json::to_string(&next)?
        } else {
            serde_json::to_string(&result.next)?
        }
        .into();
        if body.len() > STATE_LIMIT {
            if self.shared() {
                bail!(507, "state_over_budget" => "The state of this Battle is larger than this service can store. Nothing was changed.");
            }
            bail!(503, "Coordination state exceeds the local runtime limit.");
        }
        let scored = result.deltas.iter().any(|(_, delta)| *delta != 0.0);
        if save == Save::Lazily
            && !scored
            && let Some(row) = self.matches.borrow_mut().get_mut(&event.event_id)
            && row
                .saved
                .as_ref()
                .is_some_and(|(_, at)| now - at < FLUSH_INTERVAL_MS)
        {
            row.body = body;
            return Ok(());
        }
        self.store.transaction(|| {
            self.store
                .put_coordination(&event.event_id, &problem.problem_id, &body)?;
            self.award(event, problem, &result.deltas, save == Save::Anew)?;
            self.capture_event(&event.event_id)?;
            self.capture_triggers(event)?;
            receipt()
        })?;
        if let Some(row) = self.matches.borrow_mut().get_mut(&event.event_id) {
            row.saved = Some((Rc::clone(&body), self.now()));
            row.body = body;
        }
        Ok(())
    }

    fn award(
        &self,
        event: &HostedEvent,
        problem: &Problem,
        deltas: &[(String, f64)],
        anew: bool,
    ) -> Result<()> {
        let occurred_at = iso(self.now().min(event.ends().unwrap_or(i64::MAX)));
        for (team_id, delta) in deltas.iter().filter(|(_, delta)| *delta != 0.0) {
            let mut team = self.store.team(team_id)?;
            // What a team earned in a match that is over is taken back even while the problem is
            // closed to it.
            if !anew && !self.progress_allows(&team, &problem.problem_id)? {
                continue;
            }
            let job = self
                .store
                .job_id(&event.event_id, team_id, &problem.problem_id)?;
            let Some(job_id) = job else {
                bail!(503, "Coordination roster has no deployment.");
            };
            let entry = ScoreEvent::new(
                &job_id,
                &problem.problem_id,
                "coordination",
                *delta,
                occurred_at.clone(),
            )
            .with_result(if *delta > 0.0 {
                Verdict::Ok
            } else {
                Verdict::Wrong
            });
            team.score_events.insert(0, entry);
            team.score = Num(projected_score(event, &team.score_events)?.total);
            self.store.put_team(&team)?;
        }
        Ok(())
    }

    /// Starts the Battle over at the current moment of the event. The match that ends is kept beside
    /// the new one, and what the teams earned in it is taken back.
    pub(crate) fn restart_match(&self, event: &HostedEvent, problem_id: &str) -> Result<Value> {
        let refused = |status, reason: &str| Err(refuse_as(status, reason, reason));
        use EventStatus::{Archived, Ended, Teardown};
        let over = matches!(event.status, Ended | Teardown | Archived);
        if over || event.ends().is_some_and(|ends| ends <= self.now()) {
            return refused(409, "event_ended");
        }
        let jobs = self.store.event_jobs(&event.event_id)?;
        let deployed = jobs
            .iter()
            .any(|job| job.problem_id == problem_id && job.status == JobStatus::Complete);
        let problem = battle(event).filter(|each| deployed && each.problem_id == problem_id);
        let Some(problem) = problem else {
            return refused(404, "not_found");
        };
        let current = self.load_match(event, problem)?;
        let mut ended = serde_json::to_string(&current)?;
        if self.match_runs(event) {
            // A match that cannot go on is a reason to start over. It is kept as it was then.
            match self.advance(event, problem, &current) {
                Ok(last) => {
                    let last = serde_json::to_string(&last.next)?;
                    if last.len() <= STATE_LIMIT {
                        ended = last;
                    }
                }
                Err(error) => self.platform.log(&format!(
                    "The match that ends in event {} could not be brought up to date: {error}",
                    event.event_id
                )),
            }
        }
        let created = LocalMatch {
            scores: self.earned(event, problem)?,
            ..self.create_match(event, problem)?
        };
        let result = self.advance(event, problem, &created)?;
        let mut name = [0_u8; 16];
        self.platform.random(&mut name);
        let run = format!("r{}", crate::js::hex(&name));
        let earlier = event.coordination_runs.first();
        let previous = earlier.map_or(FIRST_RUN, String::as_str);
        let mut runs = vec![run.clone(), previous.to_owned()];
        runs.extend(event.coordination_runs.iter().skip(1).cloned());
        let retired = runs.split_off(runs.len().min(KEPT_RUNS));
        let mut next = HostedEvent {
            coordination_runs: runs,
            ..event.clone()
        };
        // An ended match has a row of its own; no problem is called like that.
        let row = |run: &str| format!("{problem_id}#{run}");
        self.save_match(event, problem, &result, Save::Anew, || {
            for run in &retired {
                self.store.delete_coordination(&event.event_id, &row(run))?;
            }
            self.store
                .put_coordination(&event.event_id, &row(previous), &ended)?;
            self.save_event(&mut next)
        })?;
        Ok(json!({
            "eventId": event.event_id,
            "problemId": problem_id,
            "runId": run,
            "previousRunId": previous,
        }))
    }

    /// What the ledger holds of the current match for every team.
    fn earned(&self, event: &HostedEvent, problem: &Problem) -> Result<Map<String, Value>> {
        let teams = self.store.teams(&event.event_id)?.into_iter();
        let earned = teams.map(|team| {
            let entries = team.score_events.iter();
            let entries = entries.filter(|entry| {
                entry.source == "coordination" && entry.problem_id == problem.problem_id
            });
            let points: f64 = entries.map(|entry| entry.points.0).sum();
            (team.team_id, Num(points).into())
        });
        Ok(earned.collect())
    }

    /// Adds the lock that is ending to the time excluded from the shared Battle clock.
    pub(crate) fn account_unlock(&self, event: &mut HostedEvent, locked: bool) {
        if battle(event).is_none() || locked || !event.scoring_locked {
            return;
        }
        let locked_at = event
            .scoring_locked_at
            .as_deref()
            .and_then(crate::js::parse_date);
        let Some((locked_at, starts)) = locked_at.zip(event.starts()) else {
            return;
        };
        let end = self.now().min(event.ends().unwrap_or(i64::MAX));
        let paused = (end - locked_at.max(starts)).max(0);
        event.coordination_paused_ms = Some(event.coordination_paused_ms.unwrap_or(0) + paused);
    }

    pub(crate) fn assert_match_schedule(
        &self,
        event: &HostedEvent,
        body: &Map<String, Value>,
    ) -> Result<()> {
        let now = self.now();
        if battle(event).is_none() || event.starts().is_none_or(|starts| starts > now) {
            return Ok(());
        }
        let ends = body
            .get("endsAt")
            .and_then(Value::as_str)
            .and_then(crate::js::parse_date);
        if ends.is_some_and(|ends| ends < now) {
            bail!(
                409,
                "A running Battle cannot end in the past. Use End Event to stop now."
            );
        }
        let starts = body.get("startsAt");
        let moved = starts.is_some_and(|value| value.as_str() != event.starts_at.as_deref());
        if truthy(body.get("startNow")) || moved {
            bail!(
                409,
                "A running Battle's start time cannot change. Create a new event to start over."
            );
        }
        Ok(())
    }

    /// `settle` writes at once: End Event, lock and teardown are never ticked again by a read.
    pub(crate) fn tick_match(&self, event: &HostedEvent, settle: bool) -> Result<()> {
        let Some(problem) = battle(event) else {
            return Ok(());
        };
        if !self.match_runs(event) {
            return Ok(());
        }
        let current = self.load_match(event, problem)?;
        let since = current.ticked_at.map(|at| self.now() - at);
        if !settle && since.is_some_and(|since| (0..SHARED_TICK_MS).contains(&since)) {
            return Ok(());
        }
        let result = self.advance(event, problem, &current)?;
        let same = result.next.state == current.state && result.next.scores == current.scores;
        if self.shared() && same {
            return Ok(());
        }
        let save = if settle { Save::Now } else { Save::Lazily };
        self.save_match(event, problem, &result, save, || Ok(()))
    }

    /// Whether the clock of the event's Battle is running.
    fn match_runs(&self, event: &HostedEvent) -> bool {
        event.starts().is_some_and(|starts| starts <= self.now())
            && matches!(event.status, EventStatus::Ready | EventStatus::Ended)
            && !event.scoring_locked
    }

    /// The match at the current time of the event.
    fn advance(
        &self,
        event: &HostedEvent,
        problem: &Problem,
        current: &LocalMatch,
    ) -> Result<Transition> {
        transition(
            &*self.plugin(problem)?,
            current,
            &self.roster(event)?,
            &self.match_clock(event),
            None,
        )
    }

    fn roster(&self, event: &HostedEvent) -> Result<Vec<String>> {
        Ok(self
            .store
            .teams(&event.event_id)?
            .into_iter()
            .map(|team| team.team_id)
            .collect())
    }

    /// Writes every match tick SQLite does not hold yet; the host calls it before closing SQLite.
    pub fn flush_matches(&self) -> Result<()> {
        let mut rows = self.matches.borrow_mut();
        let dirty = |row: &MatchRow| row.saved.as_ref().is_none_or(|(body, _)| *body != row.body);
        if !rows.values().any(dirty) {
            return Ok(());
        }
        self.store.transaction(|| {
            for (event_id, row) in rows.iter().filter(|(_, row)| dirty(row)) {
                self.store
                    .put_coordination(event_id, &row.problem_id, &row.body)?;
            }
            Ok(())
        })?;
        let now = self.now();
        for row in rows.values_mut() {
            row.saved = Some((Rc::clone(&row.body), now));
        }
        Ok(())
    }

    fn authorize_match(&self, request: &ApiRequest) -> Result<Authorized> {
        let projection =
            request.method == "GET" && request.path == "/portal/me/coordination/projection";
        let moves = request.method == "POST" && request.path == "/portal/me/coordination/op";
        if !projection && !moves {
            bail!(404, "Unknown coordination endpoint.");
        }
        let team = self.store.authenticate_team(&request.token)?;
        let event = self.store.event(&team.event_id)?;
        let Some(problem) = battle(&event).cloned() else {
            bail!(404, "No coordination Battle in this event.");
        };
        self.assert_progress(&team, &problem.problem_id)?;
        let jobs = self.store.jobs_of(&event.event_id, &team.team_id)?;
        let job = jobs
            .into_iter()
            .find(|job| job.problem_id == problem.problem_id);
        let Some(job) =
            job.filter(|job| job.status == JobStatus::Complete && job.operation.is_none())
        else {
            bail!(409, "This team's Battle is not running.");
        };
        let playing = gate(&event, self.now());
        if moves {
            // A move outside the scoring window is a 422, not the 409 of flag submission.
            let reason = match playing {
                Gate::Ok => None,
                Gate::Locked => Some("scoring_locked"),
                Gate::NotStarted { .. } | Gate::Ended { .. } => Some("event_ended"),
            };
            if let Some(reason) = reason {
                return Err(refuse_as(422, reason, reason));
            }
        } else if matches!(playing, Gate::NotStarted { .. }) {
            bail!(409, "The event has not started.");
        }
        // The first run is this authenticated team's deployment. Old portal requests are refused
        // before receipt lookup or any tick; the supplied ID never selects another match.
        let current = event.coordination_runs.first().unwrap_or(&job.job_id);
        let stale = || match event.coordination_runs.is_empty() {
            true => refuse_as(409, "This Battle run is no longer current.", "stale_run"),
            // The portal reads the new run when it is told this.
            false => refuse_as(409, RUN_CHANGED, RUN_CHANGED),
        };
        let operation = if moves {
            let body = object(request.body.as_ref())?;
            if body.contains_key("teamId") || body.contains_key("eventId") {
                bail!(400, "Identity comes from the authenticated team key.");
            }
            if body
                .get("runId")
                .is_some_and(|run| run.as_str() != Some(current))
            {
                return Err(stale());
            }
            object(body.get("op"))?;
            Some(body.clone())
        } else {
            if request.query.get("runId").is_some_and(|run| run != current) {
                return Err(stale());
            }
            None
        };
        Ok(Authorized {
            team,
            event,
            problem,
            operation,
        })
    }

    pub(crate) fn match_request(&self, request: &ApiRequest) -> Result<ApiResponse> {
        let Authorized {
            team,
            event,
            problem,
            operation,
        } = self.authorize_match(request)?;
        let fingerprint = request_fingerprint(&request.path, operation.as_ref());
        if let Some(nonce) = &request.nonce {
            assert_nonce(nonce)?;
            if let Some(receipt) = self.store.receipt(&team.team_id, nonce, &fingerprint)? {
                return Ok(ApiResponse::new(
                    receipt.status,
                    Value::Object(receipt.body),
                ));
            }
        }
        self.tick_match(&event, false)?;
        let plugin = self.plugin(&problem)?;
        let current = self.load_match(&event, &problem)?;
        let Some(body) = operation else {
            let projection = plugin.project_for_team(&current.state, &team.team_id)?;
            return Ok(ApiResponse::ok(json!({ "projection": projection })));
        };
        let result = transition(
            &*plugin,
            &current,
            &self.roster(&event)?,
            &self.match_clock(&event),
            Some((&team.team_id, &body["op"])),
        )?;
        let (status, answer) = match &result.rejection {
            Some(reason) => (422, crate::object!({ "error": reason })),
            None => {
                let projection = plugin.project_for_team(&result.next.state, &team.team_id)?;
                (200, crate::object!({ "projection": projection }))
            }
        };
        self.save_match(&event, &problem, &result, Save::Now, || {
            match &request.nonce {
                Some(nonce) => {
                    self.store
                        .put_receipt(&team.team_id, nonce, &fingerprint, status, &answer)
                }
                None => Ok(()),
            }
        })?;
        Ok(ApiResponse::new(status, Value::Object(answer)))
    }
}

pub(crate) fn battle(event: &HostedEvent) -> Option<&Problem> {
    event.problems.iter().find(|problem| coordinates(problem))
}

pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

pub(crate) fn assert_nonce(nonce: &str) -> Result<()> {
    let valid = (8..=128).contains(&nonce.len())
        && nonce
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(crate::error::refuse(400, "Invalid Idempotency-Key."))
    }
}

/// Identifies one request body for replay detection, exactly as `JSON.stringify` spelled it.
pub(crate) fn request_fingerprint(path: &str, body: Option<&Map<String, Value>>) -> String {
    let empty = Map::new();
    sha256_hex(json!({ "path": path, "body": body.unwrap_or(&empty) }).to_string())
}
